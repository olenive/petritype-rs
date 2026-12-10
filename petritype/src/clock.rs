//! The clocks the library reads: the monotonic one the real-time limits
//! read, and the wall clock a launch is stamped with, std's, or in a
//! browser, which has none std can read, the page's through `web-time`.

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use std::time::Instant;
#[cfg(not(target_arch = "wasm32"))]
pub use std::time::SystemTime;
#[cfg(target_arch = "wasm32")]
pub(crate) use web_time::Instant;
#[cfg(target_arch = "wasm32")]
pub use web_time::SystemTime;
