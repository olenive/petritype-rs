//! Property-based and stateful tests for `petritype`, organized by stage.

mod asynchronous;
mod clock;
mod common;
mod lifecycle;
mod nested;
#[cfg(feature = "serde")]
mod refused_loads;
mod refused_writes;
mod search;

#[path = "../support/mod.rs"]
mod support;
