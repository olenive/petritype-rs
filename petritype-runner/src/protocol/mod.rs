//! The wire shapes of the net protocol, as serde types.
//!
//! Everything here is keyed by names, with token ids as strings, exactly as
//! [PROTOCOL.md](https://github.com/olenive/petritype/blob/main/PROTOCOL.md)
//! writes it. Nothing in this module knows about a [`Net`](petritype::Net):
//! turning the core's ids and events into these shapes is the owner's job.
//! The shapes live here and not in the core so that a wire format the core
//! does not own cannot freeze the core's types.
//!
//! Optional fields are omitted, never `null`, unless the protocol says
//! otherwise (`progress.last_landed` and `progress.last_progress_at` are
//! `null` by design).
//!
//! A key's value is the core's [`KeyValue`](petritype::KeyValue): a string,
//! an integer or a boolean, written as the bare JSON value (PROTOCOL.md
//! §13.1).
//!
//! The address of an inner net, its `path`, is a list of [`PathStep`]s, one
//! per level from the loaded net down (PROTOCOL.md §12.1), never text: no
//! character in a name has a special meaning.

mod address;
mod amount;
mod binding_function;
mod filter;
mod framing;
mod guard;
mod lengths;
mod notifications;
mod results;
mod shape;
mod state;
mod timing;
mod topology;

pub use address::{PathStep, PlaceName, parse_path};
pub use amount::{
    Amount, AmountDoes, AmountLimit, ArcAmount, FiringAmount, Level, PlaceQuantity, QuantityKind,
    WaitingAmount,
};
pub use binding_function::BindingFunction;
pub use filter::Filter;
pub use framing::{
    ErrorBody, ErrorCode, Malformed, OtherReason, Outcome, RefusedWrite, Request, Response,
};
pub use guard::{ArcKey, Guard};
pub use lengths::{instant, seconds};
pub use notifications::{
    EnabledTransitions, Enabling, FailureKind, FiringToken, HeldPlace, HiddenKind, KeyFailure,
    Keys, LaunchValue, Longest, Notification, OutrankedBy, Produced, PutBack, ThreadLimit,
};
pub use results::{
    Describe, DistinctResult, Fired, FiringStatus, Firings, LogEntry, LogOutcome, LogToken,
    NetDescription, ParamDescription, PlaceTokens, Pressed, QueryMatch, QueryResult, TokenBody,
    TokenValue,
};
pub use state::{
    AbandonedFiring, Clock, ClockKind, Counts, CriterionPlace, EndReason, FailureInside, HeldBack,
    HeldBackBy, HeldBackByKind, Holder, InFlightFiring, InFlightToken, InnerNet, LeftBehind, Limit,
    Marking, NotFiredHere, PlaceEntry, PlaceMarking, PortEntry, Progress, Rate, ReservedFiring,
    RoomReserved, State, SubnetEntry, SubnetMarking, Token, TransitionState, WaitedFor,
    WaitedForKind, Waiting, WaitingDue, WaitingHolder, WaitingHolderState, WaitingKind,
    WaitingToken, WaitingUse, WorkInside,
};
pub use timing::{Timing, TimingArgument};
pub use topology::{
    AtMost, BatchAtMost, Control, ControlConfig, Count, Direction, Does, ExternalState, Fill, Key,
    KeyKind, ListOf, Place, PlaceStyle, PlacementFunction, Priority, Reach, TieBreak, Topology,
    TopologyArc, TopologyCriterion, Transition, TransitionDetail,
};

#[cfg(test)]
pub(crate) use framing::to_value;
pub(crate) use framing::{HEARTBEAT_WRITES, to_line};

/// The protocol version this crate speaks. A reader of version 4 does not
/// read version 3 (PROTOCOL.md §10).
pub const PROTOCOL_VERSION: u32 = 4;

/// What every Rust runner reports as its `runtime`.
pub const RUNTIME: &str = "rust";
