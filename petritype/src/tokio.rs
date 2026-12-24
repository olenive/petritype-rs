//! A [`Spawner`] for a Tokio runtime (feature `tokio`): the one line a
//! program on Tokio writes to give its net an executor for its async
//! functions ([`Net::set_spawner`](crate::Net::set_spawner)).
//!
//! ```
//! # use petritype::{Loan, NetBuilder, TakeArc};
//! # let mut b = NetBuilder::new();
//! # let urls = b.place::<String>("Urls");
//! # let pages = b.place::<String>("Pages");
//! # b.seed(urls, ["https://example.com".to_owned()]);
//! # b.transition_async("Fetch", (TakeArc::new(urls).named("url"),), (pages.named("page"),),
//! #     |url: Loan<String>| async move { (format!("the page at {}", *url),) });
//! let runtime = tokio::runtime::Builder::new_multi_thread().build()?;
//! let mut net = b.build()?;
//! net.set_spawner(petritype::tokio::from_handle(runtime.handle().clone()))?;
//! net.fire_with(None, petritype::Launch::WAIT)?;
//! assert_eq!(net.count(pages.id()), 1);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! A call that waits blocks its thread: inside the runtime it goes where
//! blocking is allowed, `tokio::task::spawn_blocking`. A current-thread
//! runtime runs its tasks only on the thread that drives it, so its spawner
//! is the calling-thread kind, and a wait for an async function on it is
//! refused ([`WaitWouldBlock`](crate::WaitWouldBlock)). A runtime shut down
//! lets go of its tasks: each firing fails as cancelled at the net's next
//! call.

use ::tokio::runtime::{Handle, RuntimeFlavor, TryCurrentError};

use crate::firing::{FiringTask, Spawner};

/// The spawner of the Tokio runtime the calling code runs in.
///
/// # Errors
///
/// Tokio's [`TryCurrentError`] where the calling code runs in no runtime.
pub fn current() -> Result<Spawner, TryCurrentError> {
    Ok(from_handle(Handle::try_current()?))
}

/// The spawner of the runtime `handle` belongs to, which hands it each task
/// and lets go of its `JoinHandle`. Its kind is read from the runtime's
/// flavour: a current-thread runtime's runs work only on the calling
/// thread, and a multi-thread runtime's on threads of its own.
pub fn from_handle(handle: Handle) -> Spawner {
    let calling_thread = handle.runtime_flavor() == RuntimeFlavor::CurrentThread;
    let spawn = move |task: FiringTask| {
        drop(handle.spawn(task));
        Ok(())
    };
    if calling_thread {
        Spawner::on_calling_thread(spawn)
    } else {
        Spawner::on_own_threads(spawn)
    }
}
