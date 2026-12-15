//! A timing function that changes what it captured, which makes it `FnMut`.
//!
//! A timing keeps nothing between calls and gives the same answer for the
//! same start and parameters, so a timing function is `Fn`.

use std::time::{Duration, SystemTime};

use petritype::Timing;

fn main() {
    let mut calls = 0_u32;
    let _ = Timing::function("slower each time", (), move |start: SystemTime| {
        calls += 1;
        start.checked_add(Duration::from_secs(u64::from(calls)))
    });
}
