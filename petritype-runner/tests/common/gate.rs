//! What holds a transition function and what hears it return, for the tests
//! that drive an [`Owner`] with no process: a [`Gate`] a function waits at
//! until the test lets it through, which keeps its firing in flight across
//! the requests that follow, and [`Wakes`], which hears each function of
//! the loaded net return through [`Owner::wake_on_return`]. [`settle`]
//! feeds an input and what follows it as the transcripts' replayer does.
//! None of them sleeps or polls, and each gives up after [`PATIENCE`], so
//! that a test that fails does so rather than hang.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Wake};
use std::time::Duration;

use petritype::{SpawnRefused, Spawner};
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

/// Wakes the thread that polls a task.
struct Unpark(std::thread::Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// An executor that runs each task handed it on a thread of its own, to its
/// end, and takes none while `refusing` says so.
pub fn refusing_executor(refusing: &'static AtomicBool) -> Spawner {
    Spawner::on_own_threads(move |task| {
        if refusing.load(Ordering::SeqCst) {
            return Err(SpawnRefused {
                reason: "it takes no task here".to_owned(),
            });
        }
        std::thread::spawn(move || run_to_its_end(task));
        Ok(())
    })
}

/// Polls `task` to its end on this thread, which sleeps until it is woken.
pub fn run_to_its_end(task: impl Future<Output = ()>) {
    let mut task = std::pin::pin!(task);
    let waker = Arc::new(Unpark(std::thread::current())).into();
    while task
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending()
    {
        std::thread::park();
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
        let lines = owner.handle(input);
        for line in &lines {
            if let Outgoing::Line(line) = line {
                no_core_id(line);
            }
        }
        done.extend(lines);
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

/// The `Debug` forms of the library's ids, which no text for people the
/// runner writes spells: the wire names a net, a place and a transition by
/// its name, and a token and a firing by the number its fields carry
/// (PROTOCOL.md §3).
pub const CORE_IDS: [&str; 5] = [
    "NetId(",
    "PlaceId(",
    "TransitionId(",
    "TokenId(",
    "FiringId(",
];

/// The fields that hold text for people (PROTOCOL.md §3): an error's
/// `message`, a `waiting`'s `words`, the `error` of a failure, in a line,
/// an answer or a log entry, and a press's `reason`.
const TEXTS: [&str; 4] = ["message", "words", "error", "reason"];

/// Fails where `line`, a line the runner wrote, has a text for people
/// ([`TEXTS`]) that spells an id of the library's as its `Debug` form does.
/// A net named by its template as a request addresses it, `net "Ship"
/// (nested_id 9)` or `net "Ship" (not loaded)`, is the designer's name,
/// whatever it spells.
///
/// # Panics
///
/// Where it does.
pub fn no_core_id(line: &str) {
    fn texts<'a>(value: &'a serde_json::Value, out: &mut Vec<&'a str>) {
        match value {
            serde_json::Value::Array(items) => items.iter().for_each(|item| texts(item, out)),
            serde_json::Value::Object(fields) => {
                for (key, field) in fields {
                    match field {
                        serde_json::Value::String(text) if TEXTS.contains(&key.as_str()) => {
                            out.push(text);
                        }
                        _ => texts(field, out),
                    }
                }
            }
            _ => {}
        }
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
        return;
    };
    let mut said = Vec::new();
    texts(&value, &mut said);
    let spelled: Vec<&str> = said
        .into_iter()
        .filter(|text| {
            let text = without_templates(text);
            CORE_IDS.iter().any(|id| text.contains(id))
        })
        .collect();
    assert!(
        spelled.is_empty(),
        "a text spells the library's ids: {spelled:?}"
    );
}

/// `text` without each net it names by its template as a request addresses
/// it: `net "Ship" (nested_id 9)` and `net "Ship" (not loaded)`.
fn without_templates(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("net \"") {
        kept.push_str(&rest[..at]);
        let after = &rest[at + 5..];
        let named = after.find("\" (").and_then(|close| {
            let tail = &after[close + 3..];
            let end = if tail.starts_with("not loaded)") {
                Some("not loaded)".len())
            } else {
                tail.strip_prefix("nested_id ").and_then(|digits| {
                    let count = digits.chars().take_while(char::is_ascii_digit).count();
                    (count > 0 && digits[count..].starts_with(')'))
                        .then_some("nested_id ".len() + count + 1)
                })
            };
            end.map(|end| close + 3 + end)
        });
        match named {
            Some(skip) => rest = &after[skip..],
            None => {
                kept.push_str("net \"");
                rest = after;
            }
        }
    }
    kept.push_str(rest);
    kept
}
