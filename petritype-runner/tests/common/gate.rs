//! What holds a transition function and what hears it return, for the tests
//! that drive an [`Owner`] with no process: a [`Gate`] a function waits at
//! until the test lets it through, which keeps its firing in flight across
//! the requests that follow, and [`Wakes`], which hears each function of
//! the loaded net return through [`Owner::wake_on_return`]. [`settle`]
//! feeds an input and what follows it as the transcripts' replayer does.
//! None of them sleeps or polls, and each gives up after [`PATIENCE`], so
//! that a test that fails does so rather than hang.

use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use petritype_runner::{Input, Outgoing, Owner};

/// How long a transition function waits at a gate, or a test for a
/// function, before it gives up: far longer than any of them takes.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// How long past the earliest real-time limit a test waits for a transition
/// function's return before it ticks the owner to fail the firing out of
/// time, so that a function that returns at the edge of its time comes home
/// for the core to judge rather than racing the tick.
const GRACE: Duration = Duration::from_millis(20);

/// A gate functions wait at until the test lets them through: one at a
/// time, or all for good. Its clones are the same gate, one for each
/// transition function that waits there.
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
    /// Functions the test has let through one at a time and that have not
    /// yet passed.
    let_through: usize,
    /// How many functions have come to the gate, whether or not they
    /// passed.
    arrived: usize,
}

impl Gate {
    pub fn new() -> Gate {
        Gate::default()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What a transition function calls: waits until the gate is open or
    /// the test lets one function through.
    ///
    /// # Panics
    ///
    /// When it is still shut after [`PATIENCE`]: a panicking function fails
    /// its firing.
    pub fn pass(&self) {
        let mut state = self.state();
        state.arrived += 1;
        self.0.changed.notify_all();
        let (mut state, waited) = self
            .0
            .changed
            .wait_timeout_while(state, PATIENCE, |state| {
                !state.open && state.let_through == 0
            })
            .unwrap_or_else(PoisonError::into_inner);
        if !state.open && state.let_through > 0 {
            state.let_through -= 1;
        }
        drop(state);
        assert!(!waited.timed_out(), "the test never opened the gate");
    }

    /// Lets one transition function through: one waiting there, or the next
    /// to come.
    pub fn let_one(&self) {
        self.state().let_through += 1;
        self.0.changed.notify_all();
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

/// The returns of the functions of an owner's loaded net, heard through
/// [`Owner::wake_on_return`]: one for each transition function that
/// returned, a function the engine abandoned included, once its result is
/// with the net.
pub struct Wakes(Receiver<()>);

impl Wakes {
    /// Has `owner` tell this of each transition function's return. Given
    /// before `load`.
    pub fn of(owner: &mut Owner) -> Wakes {
        let (tell, heard) = mpsc::channel();
        owner.wake_on_return(move || {
            // A test that has stopped listening has gone: nothing to tell.
            let _ = tell.send(());
        });
        Wakes(heard)
    }

    /// Checks that every return heard so far was waited for: for a test
    /// about to let a held transition function go, whose return must be the
    /// next one heard. A function that ran on a thread within a request, an
    /// unnamed `fire` or a run's turn that fell to a net inside, was landed
    /// by the request, and its thread tells of the return after: the test
    /// takes it there.
    ///
    /// # Panics
    ///
    /// When a return was heard and not waited for.
    pub fn all_taken(&self) {
        assert!(
            self.0.try_recv().is_err(),
            "a return was heard and not waited for: the next one taken would be it"
        );
    }

    /// Waits for the next `calls` returns not waited for yet.
    ///
    /// # Panics
    ///
    /// When fewer come within [`PATIENCE`] each.
    pub fn take(&self, calls: usize) {
        for _ in 0..calls {
            self.0
                .recv_timeout(PATIENCE)
                .expect("a function returns, and the owner's wake says so");
        }
    }

    /// Waits up to `wait` for the next return: whether one came.
    fn within(&self, wait: Duration) -> bool {
        self.0.recv_timeout(wait).is_ok()
    }
}

/// What `input` makes `owner` do, and what follows it: a tick
/// each time a running net asks for one, and, when `follow`, while a firing
/// of the loaded net is in flight, each transition function's return as
/// `wakes` hears it, or a tick once the earliest real-time limit is up. A
/// test that holds a function at a gate does not follow, and hears its
/// return itself.
pub fn settle(owner: &mut Owner, wakes: &Wakes, input: Input, follow: bool) -> Vec<Outgoing> {
    let mut done = Vec::new();
    let mut next = Some(input);
    while let Some(input) = next.take() {
        done.extend(owner.handle(input));
        if owner.wants_tick() {
            next = Some(Input::Tick);
        } else if let Some(left) = owner.wake_in().filter(|_| follow) {
            next = Some(if wakes.within(left + GRACE) {
                Input::Returned
            } else {
                Input::Tick
            });
        }
    }
    done
}
