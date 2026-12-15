//! Shared `proptest` configuration helpers for the core property suites.

#![allow(dead_code, reason = "helpers are used across stage modules")]

use std::time::{Duration, SystemTime};

use proptest::test_runner::{Config, FileFailurePersistence};

/// Base timestamp for `ManualTime` tests (2027-01-15T08:00:00Z).
pub const BASE_TIME: SystemTime = SystemTime::UNIX_EPOCH;

/// Starting wall time offset from `UNIX_EPOCH` for simulated clocks.
pub fn start_time() -> SystemTime {
    BASE_TIME + Duration::from_secs(1_800_000_000)
}

/// Build a `ProptestConfig` with `default_cases` unless `PROPTEST_CASES` is set,
/// and with file failure persistence turned off so failures do not dirty the tree.
pub fn config(default_cases: u32) -> Config {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|&count| count > 0)
        .unwrap_or(default_cases);

    Config {
        cases,
        failure_persistence: Some(Box::new(FileFailurePersistence::Off)),
        ..Config::default()
    }
}

#[cfg(test)]
mod smoke {
    use proptest::prelude::*;

    use super::config;

    proptest! {
        #![proptest_config(config(32))]

        #[test]
        fn harness_runs(x in 0u32..1000, y in 0u32..1000) {
            prop_assert_eq!(x + y, y + x);
        }
    }
}
