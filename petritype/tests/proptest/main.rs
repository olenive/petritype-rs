//! Property-based and stateful tests for `petritype`, organized by stage.

mod amounts_at_a_port;
mod amounts_given;
mod amounts_moved;
mod amounts_of_batches;
mod arriving;
mod asynchronous;
mod clock;
mod common;
mod completion;
mod found_by_id;
mod lifecycle;
mod nested;
mod quantities;
mod quiescent;
#[cfg(feature = "serde")]
mod refused_loads;
mod refused_writes;
mod search;
#[cfg(feature = "serde")]
mod shapes;
mod turns;
mod whole_subnet;

#[path = "../support/mod.rs"]
mod support;
