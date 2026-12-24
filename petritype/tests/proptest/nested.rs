//! Stage 4 property tests: nets inside nets (subnet places, port windows,
//! carried-net tokens, busy-token propagation, reaches, deep lifecycle, and
//! nested serde round-trips).
//!
//! Randomized action-sequence (`Vec<Op>`) state machines driven by `ManualTime`
//! and deterministic channel gates (zero wall-clock sleeps), with
//! `check_kept_answers(true)` and `record_events(true)` enabled on every outer
//! and inner net:
//!
//! 1. **Subnet places & port windows (`subnet_windows_and_deep_lifecycle`)**:
//!    Outer net with a subnet place wired through port windows (with `capacity`
//!    and `minimum`), mixing outer/inner inline & gated threaded functions,
//!    `waits_for_launch`, `tries` + `wait_between_tries`,
//!    `net_time_deadline`, `InhibitorArc` on a port, shared `ManualTime`,
//!    `Stepping` changes, `subnet_scope`, `fire_with(None, ...)`,
//!    `catch_up_deep`, and `cancel_in_flight`. Verifies port-window sync
//!    (`lift_ports`), rule 5 subnet-hold enforcement, place limits,
//!    `InFlightSummary`, event-log completeness/uniqueness, and kept
//!    answers.
//! 2. **Carried nets, busy-token propagation & reaches (`carried_nets_reaches_and_busy_tokens`)**:
//!    Outer net holding `Nested` carrier tokens with inner inline, gated
//!    threaded, reserved, read-holding, and between-tries transitions, sharing a
//!    `ManualTime` clock. Outer transitions take (consuming, passing on,
//!    `cancels_reserved`), read, and reach into carried nets (writing with
//!    `at_most`, swapping with `count(1).removes(1)`, removing with
//!    `removes_at_least(1)`, and `put_lent`). Verifies busy-token rules, reach
//!    room reservations (`forget_held`), removal eligibility against inner
//!    readers, deep `cancel_in_flight` (including carriers held by cancelled
//!    outer firings), `catch_up_deep`, and kept answers.
//! 3. **Nested serde round-trip (`nested_serde_round_trip`, `#[cfg(feature = "serde")]`)**:
//!    Randomized prefix/suffix sequences over a templated net containing a
//!    subnet place whose ports hold carried-net tokens (`Pod`s), verifying
//!    `to_json` / `Templates::restore`, `duplicate`, and `export_marking` /
//!    `import_marking` preserve marking, port sync, counts, and subsequent
//!    lockstep execution.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::num::NonZeroUsize;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use proptest::prelude::*;

use petritype::control::Value;
use petritype::{
    AskFiring, Clock, Event, FailureKind, Firing, FiringId, FiringInfo, InhibitorArc, Launch, Lent,
    ManualTime, Nested, Net, NetBuilder, NetError, NetId, Param, Parameter, PassOn, PathStep,
    PlaceId, PlaceRef, Reach, ReadArc, Stepping, SubnetRef, TakeArc, Timing, TokenId, TransitionId,
};

use crate::common::{config, start_time};
use crate::support::gate::PATIENCE;

/// A thread limit large enough for all concurrent gated calls in a test
/// case.
const ROOM: Launch = Launch {
    threads: NonZeroUsize::new(16),
    wait: false,
};

// ----- controlled transition function errors ---------------------------------

#[derive(Debug, Clone)]
struct PlannedFailure(&'static str);

impl std::fmt::Display for PlannedFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for PlannedFailure {}

#[derive(Debug)]
enum ReachFunctionError {
    Planned(&'static str),
    Net(NetError),
}

impl std::fmt::Display for ReachFunctionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Planned(msg) => f.write_str(msg),
            Self::Net(err) => std::fmt::Display::fmt(err, f),
        }
    }
}

impl std::error::Error for ReachFunctionError {}

impl From<NetError> for ReachFunctionError {
    fn from(err: NetError) -> Self {
        Self::Net(err)
    }
}

// ----- deterministic channel gate hub with RAII cleanup ----------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FunctionAction {
    Succeed,
    Fail,
}

#[derive(Debug, Clone, Copy)]
struct WaitingTicket {
    ticket: u64,
    is_outer: bool,
}

#[derive(Default)]
struct HubState {
    next_ticket: u64,
    arrived: usize,
    active_threads: usize,
    waiting: Vec<WaitingTicket>,
    released: BTreeMap<u64, FunctionAction>,
    shutdown: bool,
}

/// Coordinates outer and inner gated threaded functions deterministically
/// without wall-clock sleeps. Always paired with [`GateGuard`] so every
/// parked thread is unblocked and drained even on test failure or panic.
#[derive(Default)]
struct GateHub {
    state: Mutex<HubState>,
    changed: Condvar,
}

struct ThreadExitGuard {
    hub: Arc<GateHub>,
}

impl Drop for ThreadExitGuard {
    fn drop(&mut self) {
        let mut s = self.hub.lock();
        s.active_threads = s.active_threads.saturating_sub(1);
        self.hub.changed.notify_all();
    }
}

impl GateHub {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HubState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn park(self: &Arc<Self>, is_outer: bool) -> FunctionAction {
        let mut s = self.lock();
        s.active_threads += 1;
        let _exit = ThreadExitGuard {
            hub: Arc::clone(self),
        };
        if s.shutdown {
            return FunctionAction::Fail;
        }
        let ticket = s.next_ticket;
        s.next_ticket += 1;
        s.arrived += 1;
        s.waiting.push(WaitingTicket { ticket, is_outer });
        self.changed.notify_all();

        let (mut s, waited) = self
            .changed
            .wait_timeout_while(s, PATIENCE, |st| {
                !st.shutdown && !st.released.contains_key(&ticket)
            })
            .unwrap_or_else(PoisonError::into_inner);
        assert!(
            !waited.timed_out(),
            "GateHub ticket {ticket} never released"
        );
        s.released.remove(&ticket).unwrap_or(FunctionAction::Fail)
    }

    fn wait_arrived(&self, expected: usize) {
        let s = self.lock();
        let (s, waited) = self
            .changed
            .wait_timeout_while(s, PATIENCE, |st| st.arrived < expected)
            .unwrap_or_else(PoisonError::into_inner);
        let got = s.arrived;
        drop(s);
        assert!(
            !waited.timed_out(),
            "expected {expected} threaded functions to arrive at GateHub, got {got}"
        );
    }

    fn release_matching(
        &self,
        slot: usize,
        action: FunctionAction,
        mut filter: impl FnMut(&WaitingTicket) -> bool,
    ) -> bool {
        let mut s = self.lock();
        let matching: Vec<usize> = s
            .waiting
            .iter()
            .enumerate()
            .filter_map(|(i, w)| filter(w).then_some(i))
            .collect();
        if matching.is_empty() {
            return false;
        }
        let idx = matching[slot % matching.len()];
        let entry = s.waiting.remove(idx);
        s.released.insert(entry.ticket, action);
        self.changed.notify_all();
        true
    }

    fn release_all(&self, action: FunctionAction) -> usize {
        let mut s = self.lock();
        let mut count = 0;
        for entry in std::mem::take(&mut s.waiting) {
            s.released.insert(entry.ticket, action);
            count += 1;
        }
        if count > 0 {
            self.changed.notify_all();
        }
        count
    }

    fn shutdown_and_drain(&self) {
        let mut s = self.lock();
        s.shutdown = true;
        for entry in std::mem::take(&mut s.waiting) {
            s.released.insert(entry.ticket, FunctionAction::Fail);
        }
        self.changed.notify_all();
        let _ = self
            .changed
            .wait_timeout_while(s, Duration::from_secs(5), |st| st.active_threads > 0);
    }
}

struct GateGuard {
    hub: Arc<GateHub>,
}

impl GateGuard {
    fn new(hub: Arc<GateHub>) -> Self {
        Self { hub }
    }
}

impl Drop for GateGuard {
    fn drop(&mut self) {
        self.hub.shutdown_and_drain();
    }
}

/// Shared `wake_on_return` channel attached to the outer net and every inner
/// net so we can deterministically wait for released functions to deliver
/// their results before calling `catch_up_deep` or `cancel_in_flight`.
struct ReturnChannel {
    tx: Sender<()>,
    rx: Receiver<()>,
}

impl ReturnChannel {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self { tx, rx }
    }

    fn attach(&self, net: &mut Net) {
        let tx = self.tx.clone();
        net.wake_on_return(move || {
            let _ = tx.send(());
        });
    }

    fn wait_one(&self) {
        self.rx
            .recv_timeout(PATIENCE)
            .expect("released function returns and notifies wake_on_return");
    }

    fn wait_n(&self, count: usize) {
        for _ in 0..count {
            self.wait_one();
        }
    }
}

// ----- shared helpers --------------------------------------------------------

fn stepping_from(choice: u8) -> Stepping {
    match choice % 4 {
        0 => Stepping::InnerFirst,
        1 => Stepping::TakeTurns,
        2 => Stepping::OuterFirst,
        _ => Stepping::Passive,
    }
}

fn u32_tokens(net: &Net, place: PlaceId) -> Vec<(TokenId, u32)> {
    net.tokens(place)
        .map(|(id, val)| (id, *val.downcast_ref::<u32>().expect("u32 token")))
        .collect()
}

/// Unwraps one layer of `Event::Subnet` or `Event::Nested` into `(path, nested_ids, inner_event)`.
fn unwrap_event(event: &Event) -> (Vec<PathStep>, Vec<NetId>, &Event) {
    match event {
        Event::Subnet {
            place,
            nested_id,
            event,
        } => {
            let (mut path, mut ids, leaf) = unwrap_event(event);
            path.insert(0, PathStep::Subnet { place: *place });
            ids.insert(0, *nested_id);
            (path, ids, leaf)
        }
        Event::Nested {
            place,
            token,
            net,
            nested_id,
            event,
        } => {
            let (mut path, mut ids, leaf) = unwrap_event(event);
            path.insert(
                0,
                PathStep::Token {
                    place: *place,
                    token: *token,
                    net: net.clone(),
                },
            );
            ids.insert(0, *nested_id);
            (path, ids, leaf)
        }
        other => (Vec::new(), Vec::new(), other),
    }
}

/// Checks place limits (`capacity`, `minimum`, `Holding` fields) for every
/// non-subnet place of `net`, and updates `prev_counts`.
fn check_place_limits(
    net: &Net,
    prev_counts: &mut BTreeMap<PlaceId, u32>,
    label: &str,
) -> Result<(), TestCaseError> {
    for (pid, info) in net.places() {
        if info.subnet {
            continue;
        }
        let h = net.holding(pid);
        let count = net.count(pid) as u32;
        prop_assert_eq!(h.present, count, "{}: holding.present != count", label);
        prop_assert_eq!(
            h.held,
            h.present + h.out + h.coming,
            "{}: holding.held != present + out + coming on {}",
            label,
            info.name
        );
        if let Some(cap) = info.capacity {
            prop_assert!(
                h.held <= cap,
                "{}: place {} exceeded capacity {}: held={} (present={}, out={}, coming={})",
                label,
                info.name,
                cap,
                h.held,
                h.present,
                h.out,
                h.coming
            );
            prop_assert_eq!(
                h.room,
                Some(cap - h.held),
                "{}: holding.room mismatch on {}",
                label,
                info.name
            );
        } else {
            prop_assert_eq!(h.room, None, "{}: unbounded place has Some(room)", label);
            prop_assert_eq!(h.coming, 0, "{}: unbounded place has coming > 0", label);
        }
        if info.minimum > 0
            && let Some(&prev) = prev_counts.get(&pid)
        {
            if prev >= info.minimum {
                prop_assert!(
                    count >= info.minimum,
                    "{}: place {} dropped from {} below minimum {}",
                    label,
                    info.name,
                    prev,
                    info.minimum
                );
            } else {
                prop_assert!(
                    count >= prev,
                    "{}: place {} dropped from {} to {} while below minimum {}",
                    label,
                    info.name,
                    prev,
                    count,
                    info.minimum
                );
            }
        }
        prev_counts.insert(pid, count);
    }
    Ok(())
}

/// Exercises read APIs on `net` so `check_kept_answers(true)` validates cached
/// answers, readiness, waits, and summaries against fresh recomputations.
fn exercise_kept_checks(net: &Net, label: &str) -> Result<(), TestCaseError> {
    let enabled = net.enabled();
    let firable = net
        .firable()
        .map_err(|e| TestCaseError::fail(format!("{label}: firable() failed: {e}")))?;
    let enabled_set: BTreeSet<TransitionId> = enabled.iter().copied().collect();
    for &t in &firable {
        prop_assert!(
            enabled_set.contains(&t),
            "{}: firable {:?} not in enabled {:?}",
            label,
            t,
            enabled
        );
    }
    for (tid, _) in net.transitions() {
        let _deg = net.transition_status(tid).unwrap().enabling_degree;
    }
    let _ = net.waiting();
    let _ = net.is_quiescent_deep();
    let _ = net.next_due();
    Ok(())
}

/// Checks `InFlightSummary` of a single leaf net (no inner nets) against its
/// live lists.
fn check_leaf_summary(net: &Net, label: &str) -> Result<(), TestCaseError> {
    let s = net.in_flight_summary();
    let in_flight = net.firings_in_flight();
    let reserved = net.firings_reserved();
    let between = net.firings_between_tries();
    let abandoned = net.abandoned();
    prop_assert_eq!(s.in_flight, in_flight.len(), "{}: leaf in_flight", label);
    prop_assert_eq!(s.reserved, reserved.len(), "{}: leaf reserved", label);
    prop_assert_eq!(
        s.between_tries,
        between.len(),
        "{}: leaf between_tries",
        label
    );
    prop_assert_eq!(s.abandoned, abandoned.len(), "{}: leaf abandoned", label);
    if in_flight.is_empty() {
        prop_assert_eq!(s.longest, None, "{}: leaf longest should be None", label);
    } else {
        let longest = s.longest.expect("leaf longest should be Some");
        let earliest = in_flight
            .iter()
            .map(|f| f.launched_at)
            .min()
            .expect("non-empty");
        prop_assert_eq!(
            longest.launched_at,
            earliest,
            "{}: leaf longest launched_at != earliest",
            label
        );
    }
    Ok(())
}

/// Lifecycle phase per `(NetId, FiringId)` tracked across events of a net tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Reserved,
    InFlight { try_number: u32 },
    BetweenTries { try_number: u32 },
    Ended,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct EndedKey {
    net: NetId,
    firing: FiringId,
    path: Vec<PathStep>,
    nested_ids: Vec<NetId>,
}

/// Deep lifecycle event auditor for outer + inner nets.
struct DeepAudit {
    outer_id: NetId,
    phases: HashMap<(NetId, u64), Phase>,
    threaded_transitions: HashSet<(NetId, TransitionId)>,
    expected_arrivals: usize,
}

impl DeepAudit {
    fn new(outer_id: NetId) -> Self {
        Self {
            outer_id,
            phases: HashMap::new(),
            threaded_transitions: HashSet::new(),
            expected_arrivals: 0,
        }
    }

    fn register_threaded(&mut self, net: NetId, transition: TransitionId) {
        self.threaded_transitions.insert((net, transition));
    }

    /// Processes all drained events from `outer`, waits for any newly spawned
    /// threaded functions to reach `hub`, and returns the exact set of
    /// firings that ended (`Landed` or `Failed`) in this step along with a
    /// flag for whether each was an inner `Cancelled` failure.
    fn process_events(
        &mut self,
        outer: &mut Net,
        hub: &GateHub,
        label: &str,
    ) -> Result<Vec<(EndedKey, bool, Option<TransitionId>)>, TestCaseError> {
        let events: Vec<Event> = outer.drain_events().collect();
        let mut ended = Vec::new();
        let mut ended_ids_this_step: HashSet<(NetId, u64)> = HashSet::new();
        let mut launched_threaded: Vec<(NetId, u64)> = Vec::new();
        let mut failed_this_step: HashSet<(NetId, u64)> = HashSet::new();

        for raw in &events {
            let (path, nested_ids, leaf) = unwrap_event(raw);
            let net_id = nested_ids.last().copied().unwrap_or(self.outer_id);
            match leaf {
                Event::Reserved { firing, .. } => {
                    let key = (net_id, firing.get());
                    let prev = self.phases.insert(key, Phase::Reserved);
                    prop_assert!(
                        prev.is_none(),
                        "{}: duplicate Reserved for {:?}: prev={:?}",
                        label,
                        key,
                        prev
                    );
                }
                Event::Launched {
                    firing,
                    transition,
                    tokens,
                    ..
                } => {
                    let key = (net_id, firing.get());
                    if tokens.is_some() {
                        let prev = self.phases.insert(key, Phase::InFlight { try_number: 1 });
                        prop_assert!(
                            prev.is_none(),
                            "{}: duplicate direct Launched for {:?}: prev={:?}",
                            label,
                            key,
                            prev
                        );
                    } else {
                        let prev = self.phases.get_mut(&key);
                        prop_assert!(
                            matches!(prev, Some(Phase::Reserved)),
                            "{}: Launched(tokens=None) for non-reserved {:?}: {:?}",
                            label,
                            key,
                            prev
                        );
                        *prev.unwrap() = Phase::InFlight { try_number: 1 };
                    }
                    if self.threaded_transitions.contains(&(net_id, *transition)) {
                        launched_threaded.push(key);
                    }
                }
                Event::TryFailed {
                    firing, try_number, ..
                } => {
                    let key = (net_id, firing.get());
                    let cur = self.phases.get(&key).copied();
                    prop_assert_eq!(
                        cur,
                        Some(Phase::InFlight {
                            try_number: *try_number
                        }),
                        "{}: TryFailed mismatch for {:?}",
                        label,
                        key
                    );
                    self.phases.insert(
                        key,
                        Phase::BetweenTries {
                            try_number: *try_number,
                        },
                    );
                }
                Event::TryLaunched {
                    firing,
                    transition,
                    try_number,
                    ..
                } => {
                    let key = (net_id, firing.get());
                    let cur = self.phases.get(&key).copied();
                    prop_assert_eq!(
                        cur,
                        Some(Phase::BetweenTries {
                            try_number: try_number.saturating_sub(1)
                        }),
                        "{}: TryLaunched mismatch for {:?}",
                        label,
                        key
                    );
                    self.phases.insert(
                        key,
                        Phase::InFlight {
                            try_number: *try_number,
                        },
                    );
                    if self.threaded_transitions.contains(&(net_id, *transition)) {
                        launched_threaded.push(key);
                    }
                }
                Event::Landed {
                    firing, transition, ..
                } => {
                    let key = (net_id, firing.get());
                    let phase = self.phases.get_mut(&key);
                    prop_assert!(
                        matches!(phase, Some(Phase::InFlight { .. })),
                        "{}: Landed for non-InFlight {:?}: {:?}",
                        label,
                        key,
                        phase
                    );
                    *phase.unwrap() = Phase::Ended;
                    prop_assert!(
                        ended_ids_this_step.insert(key),
                        "{}: firing {:?} ended twice in one step",
                        label,
                        key
                    );
                    ended.push((
                        EndedKey {
                            net: net_id,
                            firing: *firing,
                            path,
                            nested_ids,
                        },
                        false,
                        Some(*transition),
                    ));
                }
                Event::Failed {
                    firing,
                    transition,
                    kind,
                    ..
                } => {
                    let key = (net_id, firing.get());
                    let phase = self.phases.get_mut(&key);
                    prop_assert!(
                        matches!(
                            phase,
                            Some(
                                Phase::Reserved
                                    | Phase::InFlight { .. }
                                    | Phase::BetweenTries { .. }
                            )
                        ),
                        "{}: Failed for already-ended or unknown {:?}: {:?}",
                        label,
                        key,
                        phase
                    );
                    *phase.unwrap() = Phase::Ended;
                    prop_assert!(
                        ended_ids_this_step.insert(key),
                        "{}: firing {:?} ended twice in one step",
                        label,
                        key
                    );
                    failed_this_step.insert(key);
                    let inner_cancelled = !path.is_empty() && *kind == FailureKind::Cancelled;
                    ended.push((
                        EndedKey {
                            net: net_id,
                            firing: *firing,
                            path,
                            nested_ids,
                        },
                        inner_cancelled,
                        Some(*transition),
                    ));
                }
                Event::Added { .. }
                | Event::Removed { .. }
                | Event::FunctionReturned { .. }
                | Event::Switched { .. }
                | Event::ParamChanged { .. }
                | Event::Mutated { .. }
                | Event::Resynced => {}
                other => {
                    return Err(TestCaseError::fail(format!(
                        "{label}: unexpected event: {other:?}"
                    )));
                }
            }
        }

        let mut newly_spawned = 0usize;
        for key in launched_threaded {
            if !failed_this_step.contains(&key) {
                newly_spawned += 1;
            }
        }
        if newly_spawned > 0 {
            self.expected_arrivals += newly_spawned;
            hub.wait_arrived(self.expected_arrivals);
        }

        Ok(ended)
    }
}

/// Verifies uniqueness, ended state, path/nested_ids, and completeness of a
/// `Vec<Firing>` returned by `catch_up_deep` or `cancel_in_flight`.
/// A cancel also hands back, still waiting, each firing whose cancel it asked
/// in a net an abandoned function keeps: `ended_events` are those that ended,
/// and `may_wait` says whether a function is abandoned.
/// When `allow_side_effect_inner_cancel` is true (because a `cancels_reserved`
/// outer firing landed in the same step), inner `Cancelled` events from that
/// landing may be omitted from the returned list; otherwise the sets must match
/// identically.
fn check_ended_return_list(
    returned: &[Firing],
    ended_events: &[(EndedKey, bool, Option<TransitionId>)],
    (allow_side_effect_inner_cancel, may_wait): (bool, bool),
    label: &str,
) -> Result<(), TestCaseError> {
    let mut returned_set: HashSet<EndedKey> = HashSet::new();
    let mut returned_ids: HashSet<(NetId, FiringId)> = HashSet::new();
    for f in returned {
        prop_assert!(
            returned_ids.insert((f.net(), f.id())),
            "{}: duplicate firing {:?} in returned list",
            label,
            (f.net(), f.id())
        );
        if may_wait && f.outcome().is_none() {
            prop_assert!(
                !f.path().is_empty() && (f.is_reserved() || f.is_between_tries()),
                "{}: firing {:?} handed back under way waits in a net inside",
                label,
                f.id()
            );
            continue;
        }
        prop_assert!(
            f.outcome().is_some(),
            "{}: returned firing {:?} has no outcome",
            label,
            f.id()
        );
        prop_assert!(!f.is_reserved(), "{}: returned firing is reserved", label);
        prop_assert!(
            !f.is_between_tries(),
            "{}: returned firing is between tries",
            label
        );
        returned_set.insert(EndedKey {
            net: f.net(),
            firing: f.id(),
            path: f.path().to_vec(),
            nested_ids: f.nested_ids().to_vec(),
        });
    }

    if !allow_side_effect_inner_cancel {
        let event_set: HashSet<EndedKey> = ended_events.iter().map(|(k, _, _)| k.clone()).collect();
        prop_assert_eq!(
            returned_set,
            event_set,
            "{}: returned firings != Landed/Failed events",
            label
        );
    } else {
        let all_events: HashSet<EndedKey> =
            ended_events.iter().map(|(k, _, _)| k.clone()).collect();
        let required_events: HashSet<EndedKey> = ended_events
            .iter()
            .filter_map(|(k, is_inner_cancel, _)| (!is_inner_cancel).then_some(k.clone()))
            .collect();
        for key in &returned_set {
            prop_assert!(
                all_events.contains(key),
                "{}: returned firing {:?} had no matching event",
                label,
                key
            );
        }
        for key in &required_events {
            prop_assert!(
                returned_set.contains(key),
                "{}: required ended event {:?} missing from returned list",
                label,
                key
            );
        }
    }
    Ok(())
}

// =============================================================================
// Property 1: Subnet places & port windows
// =============================================================================

#[derive(Debug, Clone)]
enum SubnetOp {
    OuterPutFeed(u32),
    OuterPutWinIn(u32),
    OuterRemoveWinOut,
    OuterFire(u8),
    OuterLaunch(u8),
    OuterCancel(u8),
    DeepFire,
    OuterStep,
    InnerPutPortIn(u32),
    InnerFire(u8),
    InnerLaunch(u8),
    InnerCancel(u8),
    ReleaseOuter {
        slot: u8,
        fail: bool,
    },
    ReleaseInner {
        slot: u8,
        fail: bool,
    },
    Advance,
    AdvanceBy(u16),
    SetStepping(u8),
    SetInnerParam {
        retry_wait_ms: u16,
        fail_retry: bool,
    },
    SetOuterParam {
        outer_wait_ms: u16,
    },
    CatchUpDeep,
    CancelInFlight,
    SweepInner,
}

fn arb_subnet_op() -> impl Strategy<Value = SubnetOp> {
    prop_oneof![
        3 => (1u32..100).prop_map(SubnetOp::OuterPutFeed),
        3 => (1u32..100).prop_map(SubnetOp::OuterPutWinIn),
        2 => Just(SubnetOp::OuterRemoveWinOut),
        6 => (0u8..5).prop_map(SubnetOp::OuterFire),
        4 => (0u8..3).prop_map(SubnetOp::OuterLaunch),
        3 => (0u8..3).prop_map(SubnetOp::OuterCancel),
        6 => Just(SubnetOp::DeepFire),
        3 => Just(SubnetOp::OuterStep),
        3 => (1u32..100).prop_map(SubnetOp::InnerPutPortIn),
        6 => (0u8..4).prop_map(SubnetOp::InnerFire),
        4 => (0u8..2).prop_map(SubnetOp::InnerLaunch),
        3 => (0u8..2).prop_map(SubnetOp::InnerCancel),
        5 => (0u8..8, any::<bool>()).prop_map(|(slot, fail)| SubnetOp::ReleaseOuter { slot, fail }),
        5 => (0u8..8, any::<bool>()).prop_map(|(slot, fail)| SubnetOp::ReleaseInner { slot, fail }),
        3 => Just(SubnetOp::Advance),
        4 => (1u16..5000).prop_map(SubnetOp::AdvanceBy),
        2 => (0u8..4).prop_map(SubnetOp::SetStepping),
        2 => (200u16..4000, any::<bool>())
            .prop_map(|(retry_wait_ms, fail_retry)| SubnetOp::SetInnerParam {
                retry_wait_ms,
                fail_retry,
            }),
        2 => (200u16..4000).prop_map(|outer_wait_ms| SubnetOp::SetOuterParam { outer_wait_ms }),
        4 => Just(SubnetOp::CatchUpDeep),
        2 => Just(SubnetOp::CancelInFlight),
        2 => Just(SubnetOp::SweepInner),
    ]
}

struct SubnetFixture {
    outer: Net,
    _hand: ManualTime,
    sub: SubnetRef,
    feed: PlaceRef<u32>,
    win_in: PlaceRef<u32>,
    win_out: PlaceRef<u32>,
    port_in: PlaceRef<u32>,
    port_out: PlaceRef<u32>,
    outer_ts: [TransitionId; 5],
    outer_reserved_ts: [TransitionId; 3],
    outer_port_holding_ts: [TransitionId; 4],
    inner_ts: [TransitionId; 4],
    inner_reserved_ts: [TransitionId; 2],
    inner_id: NetId,
    audit: DeepAudit,
}

fn build_subnet_fixture(hub: &Arc<GateHub>, returns: &ReturnChannel) -> SubnetFixture {
    let hand = ManualTime::new(start_time());

    // Build inner subnet (encapsulated by default, ports PortIn and PortOut).
    let mut ib = NetBuilder::new();
    let port_in = ib.place::<u32>("PortIn");
    let internal = ib.place::<u32>("Internal");
    let port_out = ib.place::<u32>("PortOut");
    ib.port(port_in);
    ib.port(port_out);
    ib.capacity(port_in, 4);
    ib.capacity(internal, 4);
    ib.capacity(port_out, 3);
    ib.minimum(port_out, 1);
    ib.seed(port_in, [1]);
    ib.seed(port_out, [90]);
    ib.param("retry_wait", Duration::from_secs(2));
    ib.param("fail_retry", true);

    let inner_inline = ib
        .transition(
            "InnerInline",
            (TakeArc::new(port_in).named("x"),),
            (internal.named("x").passing_on("x"),),
            |x: Lent<u32>| (x.pass_on(),),
        )
        .inline()
        .id();

    let h_read = Arc::clone(hub);
    let inner_read = ib
        .transition(
            "InnerRead",
            (ReadArc::new(port_in).named("x"),),
            (),
            move |_: &u32| -> Result<(), PlannedFailure> {
                match h_read.park(false) {
                    FunctionAction::Succeed => Ok(()),
                    FunctionAction::Fail => Err(PlannedFailure("inner read fail")),
                }
            },
        )
        .waits_for_launch()
        .auto_concurrency(2)
        .id();

    let h_work = Arc::clone(hub);
    let inner_work = ib
        .transition(
            "InnerWork",
            (TakeArc::new(internal).named("x"), AskFiring),
            (port_out.named("x").passing_on("x"),),
            move |x: Lent<u32>, _info: FiringInfo| -> Result<(PassOn<u32>,), PlannedFailure> {
                match h_work.park(false) {
                    FunctionAction::Succeed => Ok((x.pass_on(),)),
                    FunctionAction::Fail => Err(PlannedFailure("inner work fail")),
                }
            },
        )
        .waits_for_launch()
        .auto_concurrency(2)
        .tries(3)
        .wait_between_tries(Timing::after(Parameter::named("retry_wait")))
        .net_time_deadline(Timing::after(Duration::from_secs(8)))
        .id();

    let retry_attempts: Arc<Mutex<HashMap<FiringId, u32>>> = Arc::default();
    let inner_retry = ib
        .transition(
            "InnerRetry",
            (
                TakeArc::new(port_in).named("x"),
                Param::<bool>::named("fail_retry"),
                AskFiring,
            ),
            (port_out.named("x").passing_on("x"),),
            move |x: Lent<u32>,
                  fail_retry: bool,
                  info: FiringInfo|
                  -> Result<(PassOn<u32>,), PlannedFailure> {
                let attempt = {
                    let mut map = retry_attempts
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    let entry = map.entry(info.id()).or_insert(0);
                    *entry += 1;
                    *entry
                };
                if attempt == 1 || (fail_retry && attempt == 2) {
                    Err(PlannedFailure("inner retry planned"))
                } else {
                    Ok((x.pass_on(),))
                }
            },
        )
        .inline()
        .tries(3)
        .wait_between_tries(Timing::after(Parameter::named("retry_wait")))
        .id();

    let mut inner = ib.build().expect("inner subnet builds");
    inner.check_kept_answers(true);
    inner.record_events(true);
    returns.attach(&mut inner);
    let inner_id = inner.id();

    // Build outer net (exposed so writes at port windows succeed when not held).
    let mut ob = NetBuilder::new();
    ob.clock(Clock::simulated(start_time()).source(hand.clone()));
    ob.exposed();
    let feed = ob.place::<u32>("Feed");
    ob.capacity(feed, 5);
    ob.seed(feed, [10, 20]);
    let sub = ob.subnet_place("Sub", inner);
    let win_in = ob.port_of::<u32>(sub, "PortIn");
    let win_out = ob.port_of::<u32>(sub, "PortOut");
    let sink = ob.place::<u32>("Sink");
    ob.param("outer_wait", Duration::from_secs(3));

    let outer_feed_inline = ob
        .transition(
            "OuterFeedInline",
            (TakeArc::new(feed).named("x"),),
            (win_in.named("x").passing_on("x"),),
            |x: Lent<u32>| (x.pass_on(),),
        )
        .inline()
        .id();

    let h_feed = Arc::clone(hub);
    let outer_feed_slow = ob
        .transition(
            "OuterFeedSlow",
            (TakeArc::new(feed).named("x"), AskFiring),
            (win_in.named("x").passing_on("x"),),
            move |x: Lent<u32>, _info: FiringInfo| -> Result<(PassOn<u32>,), PlannedFailure> {
                match h_feed.park(true) {
                    FunctionAction::Succeed => Ok((x.pass_on(),)),
                    FunctionAction::Fail => Err(PlannedFailure("outer feed fail")),
                }
            },
        )
        .waits_for_launch()
        .auto_concurrency(2)
        .tries(2)
        .wait_between_tries(Timing::after(Parameter::named("outer_wait")))
        .net_time_deadline(Timing::after(Duration::from_secs(9)))
        .id();

    let outer_take_port_in = ob
        .transition(
            "OuterTakePortIn",
            (TakeArc::new(win_in).named("x"),),
            (sink.named("x").passing_on("x"),),
            |x: Lent<u32>| (x.pass_on(),),
        )
        .inline()
        .id();

    let h_drain = Arc::clone(hub);
    let outer_drain_out = ob
        .transition(
            "OuterDrainOut",
            (TakeArc::new(win_out).named("x"), AskFiring),
            (sink.named("x").passing_on("x"),),
            move |x: Lent<u32>, _info: FiringInfo| -> Result<(PassOn<u32>,), PlannedFailure> {
                match h_drain.park(true) {
                    FunctionAction::Succeed => Ok((x.pass_on(),)),
                    FunctionAction::Fail => Err(PlannedFailure("outer drain fail")),
                }
            },
        )
        .waits_for_launch()
        .auto_concurrency(2)
        .id();

    let h_inhib = Arc::clone(hub);
    let outer_inhibit_out = ob
        .transition(
            "OuterInhibitOut",
            (TakeArc::new(feed).named("x"), AskFiring),
            (sink.named("x").passing_on("x"),),
            move |x: Lent<u32>, _info: FiringInfo| -> Result<(PassOn<u32>,), PlannedFailure> {
                match h_inhib.park(true) {
                    FunctionAction::Succeed => Ok((x.pass_on(),)),
                    FunctionAction::Fail => Err(PlannedFailure("outer inhibit fail")),
                }
            },
        )
        .inhibitor(InhibitorArc::new(win_out).count(3).named("win_out"))
        .waits_for_launch()
        .auto_concurrency(2)
        .id();

    let mut outer = ob.build().expect("outer net builds");
    outer.check_kept_answers(true);
    outer.record_events(true);
    returns.attach(&mut outer);
    let outer_id = outer.id();

    let mut audit = DeepAudit::new(outer_id);
    audit.register_threaded(outer_id, outer_feed_slow);
    audit.register_threaded(outer_id, outer_drain_out);
    audit.register_threaded(outer_id, outer_inhibit_out);
    audit.register_threaded(inner_id, inner_read);
    audit.register_threaded(inner_id, inner_work);

    SubnetFixture {
        outer,
        _hand: hand,
        sub,
        feed,
        win_in,
        win_out,
        port_in,
        port_out,
        outer_ts: [
            outer_feed_inline,
            outer_feed_slow,
            outer_take_port_in,
            outer_drain_out,
            outer_inhibit_out,
        ],
        outer_reserved_ts: [outer_feed_slow, outer_drain_out, outer_inhibit_out],
        outer_port_holding_ts: [
            outer_feed_inline,
            outer_feed_slow,
            outer_take_port_in,
            outer_drain_out,
        ],
        inner_ts: [inner_inline, inner_read, inner_work, inner_retry],
        inner_reserved_ts: [inner_read, inner_work],
        inner_id,
        audit,
    }
}

fn check_subnet_invariants(
    f: &mut SubnetFixture,
    hub: &GateHub,
    outer_prev: &mut BTreeMap<PlaceId, u32>,
    inner_prev: &mut BTreeMap<PlaceId, u32>,
    ended_returns: Option<&[Firing]>,
    label: &str,
) -> Result<(), TestCaseError> {
    let ended_events = f.audit.process_events(&mut f.outer, hub, label)?;
    if let Some(returned) = ended_returns {
        check_ended_return_list(returned, &ended_events, (false, false), label)?;
    }

    // 1. Shared clock, port window synchronization, and place limits.
    {
        let inner = f.outer.subnet(f.sub.id()).expect("subnet present");
        prop_assert_eq!(
            f.outer.now(),
            inner.now(),
            "{}: outer and subnet clocks diverged",
            label
        );

        for (win, port, name) in [
            (f.win_in.id(), f.port_in.id(), "PortIn"),
            (f.win_out.id(), f.port_out.id(), "PortOut"),
        ] {
            prop_assert_eq!(
                u32_tokens(&f.outer, win),
                u32_tokens(inner, port),
                "{}: port window {} tokens out of sync",
                label,
                name
            );
            prop_assert_eq!(
                f.outer.count(win),
                inner.count(port),
                "{}: port window {} count out of sync",
                label,
                name
            );
            prop_assert_eq!(
                f.outer.holding(win),
                inner.holding(port),
                "{}: port window {} holding out of sync",
                label,
                name
            );
        }

        check_place_limits(&f.outer, outer_prev, &format!("{label}/outer"))?;
        check_place_limits(inner, inner_prev, &format!("{label}/inner"))?;

        // 2. Summary & deep in-flight accounting.
        check_leaf_summary(inner, &format!("{label}/inner"))?;
        let os = f.outer.in_flight_summary();
        let is = inner.in_flight_summary();
        let outer_in_flight = f.outer.firings_in_flight();
        let outer_reserved = f.outer.firings_reserved();
        let outer_between = f.outer.firings_between_tries();
        let outer_abandoned = f.outer.abandoned();
        prop_assert_eq!(
            os.in_flight,
            outer_in_flight.len() + is.in_flight,
            "{}: outer summary in_flight",
            label
        );
        prop_assert_eq!(
            os.reserved,
            outer_reserved.len() + is.reserved,
            "{}: outer summary reserved",
            label
        );
        prop_assert_eq!(
            os.between_tries,
            outer_between.len() + is.between_tries,
            "{}: outer summary between_tries",
            label
        );
        prop_assert_eq!(
            os.abandoned,
            outer_abandoned.len() + is.abandoned,
            "{}: outer summary abandoned",
            label
        );

        let earliest: Option<SystemTime> = outer_in_flight
            .iter()
            .map(|fl| fl.launched_at)
            .chain(inner.firings_in_flight().iter().map(|fl| fl.launched_at))
            .min();
        prop_assert_eq!(
            os.longest.as_ref().map(|l| l.launched_at),
            earliest,
            "{}: outer longest launched_at mismatch",
            label
        );

        // 3. Subnet-held rule (rule 5): only non-inhibitor port arcs hold the subnet.
        let holding_set: BTreeSet<TransitionId> = f.outer_port_holding_ts.iter().copied().collect();
        let expected_held = outer_in_flight
            .iter()
            .map(|x| x.transition)
            .chain(outer_reserved.iter().map(|x| x.transition))
            .chain(outer_between.iter().map(|x| x.transition))
            .any(|t| holding_set.contains(&t));
        let actual_held_by = f.outer.subnet_held_by(f.sub.id());
        prop_assert_eq!(
            actual_held_by.is_some(),
            expected_held,
            "{}: subnet_held_by={:?}, expected_held={}",
            label,
            actual_held_by,
            expected_held
        );
        if let Some(holder) = actual_held_by {
            prop_assert!(
                holding_set.contains(&holder),
                "{}: inhibitor transition {:?} should never hold subnet",
                label,
                holder
            );
            // When the subnet is held and nothing on the outer net itself can
            // launch (nor has a due outer retry), a reserved firing must cause
            // `outer.waiting()` to report `Some(...)` rather than mistaking the
            // held subnet as launchable.
            let outer_firable = f
                .outer
                .firable()
                .map_err(|e| TestCaseError::fail(format!("{label}: firable failed: {e}")))?;
            let outer_can_launch = outer_firable
                .iter()
                .any(|&t| f.outer.transition_status(t).unwrap().enabling_degree > 0);
            let outer_due_retry = f
                .outer
                .firings_between_tries()
                .iter()
                .any(|fl| fl.next_try_at <= f.outer.now());
            if !outer_can_launch && !outer_due_retry && os.reserved > 0 {
                prop_assert!(
                    f.outer.waiting().is_some(),
                    "{}: subnet held and outer cannot launch, yet waiting() is None",
                    label
                );
            }
        }

        // 4. Kept-answer checks on both outer and inner nets.
        exercise_kept_checks(&f.outer, &format!("{label}/outer"))?;
        exercise_kept_checks(inner, &format!("{label}/inner"))?;
    }

    // 5. When held, subnet_scope and port window writes are refused with SubnetHeld.
    if f.outer.subnet_held_by(f.sub.id()).is_some() {
        let scope_err = f.outer.subnet_scope(f.sub.id(), |_| ()).unwrap_err();
        prop_assert!(
            matches!(scope_err, NetError::SubnetHeld { .. }),
            "{}: expected SubnetHeld on subnet_scope, got {:?}",
            label,
            scope_err
        );
        let put_err = f.outer.try_put(f.win_in, 999).unwrap_err();
        prop_assert!(
            tells_the_subnet_held(&f.outer, f.win_in.id(), &put_err),
            "{}: expected SubnetHeld on port window try_put, got {:?}",
            label,
            put_err
        );
    }

    Ok(())
}

/// Whether `refused`, of a put of one token at `window`, a port of a subnet
/// a firing holds, tells the hold, after the port's room where it is full.
fn tells_the_subnet_held(outer: &Net, window: PlaceId, refused: &NetError) -> bool {
    let mut reasons = refused.reasons();
    let full = outer.holding(window).room == Some(0);
    let lead = !full || matches!(reasons.next(), Some(NetError::PlaceFull { .. }));
    let held: Vec<&NetError> = reasons.collect();
    lead && !held.is_empty()
        && held
            .iter()
            .all(|each| matches!(each, NetError::SubnetHeld { .. }))
}

fn run_subnet_case(ops: Vec<SubnetOp>) -> Result<(), TestCaseError> {
    let hub = GateHub::new();
    let _guard = GateGuard::new(Arc::clone(&hub));
    let returns = ReturnChannel::new();
    let mut f = build_subnet_fixture(&hub, &returns);
    let mut outer_prev = BTreeMap::new();
    let mut inner_prev = BTreeMap::new();

    check_subnet_invariants(&mut f, &hub, &mut outer_prev, &mut inner_prev, None, "init")?;

    for (idx, op) in ops.into_iter().enumerate() {
        let label = format!("step {idx} ({op:?})");
        let mut ended_returns: Option<Vec<Firing>> = None;

        match op {
            SubnetOp::OuterPutFeed(v) => {
                let _ = f.outer.try_put(f.feed, v);
            }
            SubnetOp::OuterPutWinIn(v) => {
                let was_held = f.outer.subnet_held_by(f.sub.id()).is_some();
                let res = f.outer.try_put(f.win_in, v);
                if was_held {
                    prop_assert!(
                        matches!(&res, Err(refused) if tells_the_subnet_held(&f.outer, f.win_in.id(), refused)),
                        "{}: expected SubnetHeld, got {:?}",
                        label,
                        res
                    );
                }
            }
            SubnetOp::OuterRemoveWinOut => {
                let first = f.outer.tokens(f.win_out.id()).next().map(|(tok, _)| tok);
                if let Some(tok) = first {
                    let _ = f.outer.remove(f.win_out.id(), tok);
                }
            }
            SubnetOp::OuterFire(which) => {
                let t = f.outer_ts[(which as usize) % f.outer_ts.len()];
                let _ = f.outer.fire_with(t, ROOM);
            }
            SubnetOp::OuterLaunch(which) => {
                let t = f.outer_reserved_ts[(which as usize) % f.outer_reserved_ts.len()];
                let _ = f.outer.launch_with(t, Value::None, ROOM);
            }
            SubnetOp::OuterCancel(which) => {
                let t = f.outer_reserved_ts[(which as usize) % f.outer_reserved_ts.len()];
                let _ = f.outer.cancel(t);
            }
            SubnetOp::DeepFire => {
                let _ = f.outer.fire_with(None, ROOM);
            }
            SubnetOp::OuterStep => {
                let _ = f.outer.step_with(ROOM);
            }
            SubnetOp::InnerPutPortIn(v) => {
                let port_in = f.port_in;
                let _ = f.outer.subnet_scope(f.sub.id(), |inner| {
                    let _ = inner.try_put(port_in, v);
                });
            }
            SubnetOp::InnerFire(which) => {
                let t = f.inner_ts[(which as usize) % f.inner_ts.len()];
                let _ = f.outer.subnet_scope(f.sub.id(), |inner| {
                    let _ = inner.fire_with(t, ROOM);
                });
            }
            SubnetOp::InnerLaunch(which) => {
                let t = f.inner_reserved_ts[(which as usize) % f.inner_reserved_ts.len()];
                let _ = f.outer.subnet_scope(f.sub.id(), |inner| {
                    let _ = inner.launch_with(t, Value::None, ROOM);
                });
            }
            SubnetOp::InnerCancel(which) => {
                let t = f.inner_reserved_ts[(which as usize) % f.inner_reserved_ts.len()];
                let _ = f.outer.subnet_scope(f.sub.id(), |inner| {
                    let _ = inner.cancel(t);
                });
            }
            SubnetOp::ReleaseOuter { slot, fail } => {
                let action = if fail {
                    FunctionAction::Fail
                } else {
                    FunctionAction::Succeed
                };
                if hub.release_matching(slot as usize, action, |w| w.is_outer) {
                    returns.wait_one();
                }
            }
            SubnetOp::ReleaseInner { slot, fail } => {
                let action = if fail {
                    FunctionAction::Fail
                } else {
                    FunctionAction::Succeed
                };
                if hub.release_matching(slot as usize, action, |w| !w.is_outer) {
                    returns.wait_one();
                }
            }
            SubnetOp::Advance => {
                let _ = f.outer.advance();
            }
            SubnetOp::AdvanceBy(ms) => {
                let _ = f.outer.advance_by(Duration::from_millis(u64::from(ms)));
            }
            SubnetOp::SetStepping(choice) => {
                f.outer
                    .set_stepping(f.sub.id(), stepping_from(choice))
                    .expect("subnet place accepts stepping");
            }
            SubnetOp::SetInnerParam {
                retry_wait_ms,
                fail_retry,
            } => {
                let _ = f.outer.subnet_scope(f.sub.id(), |inner| {
                    let _ = inner.set_param(
                        "retry_wait",
                        Duration::from_millis(u64::from(retry_wait_ms)),
                    );
                    let _ = inner.set_param("fail_retry", fail_retry);
                });
            }
            SubnetOp::SetOuterParam { outer_wait_ms } => {
                let _ = f.outer.set_param(
                    "outer_wait",
                    Duration::from_millis(u64::from(outer_wait_ms)),
                );
            }
            SubnetOp::CatchUpDeep => {
                let ended = f.outer.catch_up_deep().unwrap();
                for firing in &ended {
                    if firing.net() == f.inner_id {
                        prop_assert_eq!(
                            firing.path(),
                            &[PathStep::Subnet { place: f.sub.id() }],
                            "{}: subnet firing path mismatch",
                            label
                        );
                        prop_assert_eq!(
                            firing.nested_ids(),
                            &[f.inner_id],
                            "{}: subnet firing nested_ids mismatch",
                            label
                        );
                    } else {
                        prop_assert!(
                            firing.path().is_empty(),
                            "{}: outer firing should have empty path",
                            label
                        );
                    }
                }
                ended_returns = Some(ended);
            }
            SubnetOp::CancelInFlight => {
                let ended = f.outer.cancel_in_flight();
                for firing in &ended {
                    if firing.net() == f.inner_id {
                        prop_assert_eq!(
                            firing.path(),
                            &[PathStep::Subnet { place: f.sub.id() }],
                            "{}: cancelled subnet firing path mismatch",
                            label
                        );
                        prop_assert_eq!(
                            firing.nested_ids(),
                            &[f.inner_id],
                            "{}: cancelled subnet firing nested_ids mismatch",
                            label
                        );
                    } else {
                        prop_assert!(
                            firing.path().is_empty(),
                            "{}: cancelled outer firing should have empty path",
                            label
                        );
                    }
                }
                // Nothing in flight, reserved, or between tries remains at any depth.
                let os = f.outer.in_flight_summary();
                prop_assert_eq!(os.in_flight, 0, "{}: post-cancel in_flight != 0", label);
                prop_assert_eq!(os.reserved, 0, "{}: post-cancel reserved != 0", label);
                prop_assert_eq!(
                    os.between_tries,
                    0,
                    "{}: post-cancel between_tries != 0",
                    label
                );
                let inner = f.outer.subnet(f.sub.id()).expect("subnet");
                let is = inner.in_flight_summary();
                prop_assert_eq!(
                    is.in_flight,
                    0,
                    "{}: post-cancel inner in_flight != 0",
                    label
                );
                prop_assert_eq!(is.reserved, 0, "{}: post-cancel inner reserved != 0", label);
                prop_assert_eq!(
                    is.between_tries,
                    0,
                    "{}: post-cancel inner between_tries != 0",
                    label
                );
                ended_returns = Some(ended);
            }
            SubnetOp::SweepInner => {
                let _ = f.outer.subnet_scope(f.sub.id(), |inner| {
                    let _ = inner.catch_up().unwrap();
                });
            }
        }

        check_subnet_invariants(
            &mut f,
            &hub,
            &mut outer_prev,
            &mut inner_prev,
            ended_returns.as_deref(),
            &label,
        )?;
    }

    // Final deterministic drain and cleanup verification.
    let cancelled = f.outer.cancel_in_flight();
    check_subnet_invariants(
        &mut f,
        &hub,
        &mut outer_prev,
        &mut inner_prev,
        Some(&cancelled),
        "final cancel_in_flight",
    )?;
    let released = hub.release_all(FunctionAction::Succeed);
    returns.wait_n(released);
    let caught = f.outer.catch_up_deep().unwrap();
    check_subnet_invariants(
        &mut f,
        &hub,
        &mut outer_prev,
        &mut inner_prev,
        Some(&caught),
        "final catch_up_deep",
    )?;
    f.outer
        .subnet_scope(f.sub.id(), |inner| {
            let _ = inner.catch_up().unwrap();
        })
        .expect("subnet no longer held after cancel");
    check_subnet_invariants(
        &mut f,
        &hub,
        &mut outer_prev,
        &mut inner_prev,
        None,
        "final inner sweep",
    )?;
    let final_sum = f.outer.in_flight_summary();
    prop_assert_eq!(final_sum.in_flight, 0);
    prop_assert_eq!(final_sum.reserved, 0);
    prop_assert_eq!(final_sum.between_tries, 0);
    prop_assert_eq!(final_sum.abandoned, 0);
    Ok(())
}

// =============================================================================
// Property 2: Carried nets, busy-token propagation & reaches
// =============================================================================

#[derive(Debug)]
struct Carrier {
    tag: u32,
    cabin: Net,
}

impl Nested for Carrier {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("cabin", &self.cabin)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("cabin", &mut self.cabin)]
    }

    #[cfg(feature = "serde")]
    fn duplicate(&self) -> Result<Self, NetError> {
        Ok(Self {
            tag: self.tag,
            cabin: self.cabin.duplicate()?,
        })
    }
}

#[derive(Debug, Clone)]
enum CarriedOp {
    InjectCarrier(u8),
    InjectCargo(u32),
    OuterFire(u8),
    OuterLaunch(u8),
    OuterCancel(u8),
    DeepFire,
    OuterStep,
    InnerPutNotes {
        slot: u8,
        val: u32,
    },
    InnerPutBay {
        slot: u8,
        val: u32,
    },
    InnerRemoveBay {
        slot: u8,
    },
    InnerFire {
        slot: u8,
        trans: u8,
    },
    InnerLaunch {
        slot: u8,
        trans: u8,
    },
    InnerCancel {
        slot: u8,
        trans: u8,
    },
    ReleaseOuter {
        slot: u8,
        fail: bool,
    },
    ReleaseInner {
        slot: u8,
        fail: bool,
    },
    Advance,
    AdvanceBy(u16),
    SetStepping(u8),
    SetOuterParams {
        write_count: u8,
        cancel_fail: bool,
    },
    SetInnerParams {
        slot: u8,
        retry_wait_ms: u16,
        fail_retry: bool,
    },
    CatchUpDeep,
    CancelInFlight,
    SweepInner {
        slot: u8,
    },
}

fn arb_carried_op() -> impl Strategy<Value = CarriedOp> {
    prop_oneof![
        2 => (1u8..=3).prop_map(CarriedOp::InjectCarrier),
        3 => (1u32..100).prop_map(CarriedOp::InjectCargo),
        8 => (0u8..8).prop_map(CarriedOp::OuterFire),
        5 => (0u8..3).prop_map(CarriedOp::OuterLaunch),
        3 => (0u8..3).prop_map(CarriedOp::OuterCancel),
        5 => Just(CarriedOp::DeepFire),
        2 => Just(CarriedOp::OuterStep),
        3 => (0u8..4, 1u32..100).prop_map(|(slot, val)| CarriedOp::InnerPutNotes { slot, val }),
        3 => (0u8..4, 1u32..100).prop_map(|(slot, val)| CarriedOp::InnerPutBay { slot, val }),
        2 => (0u8..4).prop_map(|slot| CarriedOp::InnerRemoveBay { slot }),
        7 => (0u8..4, 0u8..4).prop_map(|(slot, trans)| CarriedOp::InnerFire { slot, trans }),
        5 => (0u8..4, 0u8..2).prop_map(|(slot, trans)| CarriedOp::InnerLaunch { slot, trans }),
        3 => (0u8..4, 0u8..2).prop_map(|(slot, trans)| CarriedOp::InnerCancel { slot, trans }),
        5 => (0u8..8, any::<bool>()).prop_map(|(slot, fail)| CarriedOp::ReleaseOuter { slot, fail }),
        5 => (0u8..8, any::<bool>()).prop_map(|(slot, fail)| CarriedOp::ReleaseInner { slot, fail }),
        3 => Just(CarriedOp::Advance),
        4 => (1u16..5000).prop_map(CarriedOp::AdvanceBy),
        2 => (0u8..4).prop_map(CarriedOp::SetStepping),
        3 => (0u8..3, any::<bool>()).prop_map(|(write_count, cancel_fail)| {
            CarriedOp::SetOuterParams {
                write_count,
                cancel_fail,
            }
        }),
        2 => (0u8..4, 200u16..4000, any::<bool>()).prop_map(
            |(slot, retry_wait_ms, fail_retry)| CarriedOp::SetInnerParams {
                slot,
                retry_wait_ms,
                fail_retry,
            },
        ),
        4 => Just(CarriedOp::CatchUpDeep),
        2 => Just(CarriedOp::CancelInFlight),
        2 => (0u8..4).prop_map(|slot| CarriedOp::SweepInner { slot }),
    ]
}

struct CarriedInnerIds {
    net_id: NetId,
    bay: PlaceRef<u32>,
    notes: PlaceRef<u32>,
    ts: [TransitionId; 4],
    reserved_ts: [TransitionId; 2],
}

fn build_carrier(
    tag: u32,
    initial_bay: u8,
    hub: &Arc<GateHub>,
    returns: &ReturnChannel,
    threaded: &mut HashSet<(NetId, TransitionId)>,
) -> (Carrier, CarriedInnerIds) {
    let mut b = NetBuilder::new();
    let bay = b.place::<u32>("Bay");
    let notes = b.place::<u32>("Notes");
    b.port(bay);
    b.port(notes);
    b.capacity(bay, 3);
    b.minimum(bay, 1);
    let bay_count = u32::from(initial_bay.clamp(1, 3));
    b.seed(bay, 1..=bay_count);
    b.seed(notes, [10]);
    b.param("retry_wait", Duration::from_secs(2));
    b.param("fail_retry", true);

    let inner_load = b
        .transition(
            "InnerLoad",
            (TakeArc::new(notes).named("x"),),
            (bay.named("x").passing_on("x"),),
            |x: Lent<u32>| (x.pass_on(),),
        )
        .inline()
        .id();

    let h_work = Arc::clone(hub);
    let inner_work = b
        .transition(
            "InnerWork",
            (TakeArc::new(bay).named("x"), AskFiring),
            (notes.named("x").passing_on("x"),),
            move |x: Lent<u32>, _info: FiringInfo| -> Result<(PassOn<u32>,), PlannedFailure> {
                match h_work.park(false) {
                    FunctionAction::Succeed => Ok((x.pass_on(),)),
                    FunctionAction::Fail => Err(PlannedFailure("carried work fail")),
                }
            },
        )
        .waits_for_launch()
        .auto_concurrency(2)
        .tries(3)
        .wait_between_tries(Timing::after(Parameter::named("retry_wait")))
        .net_time_deadline(Timing::after(Duration::from_secs(8)))
        .id();

    let h_read = Arc::clone(hub);
    let inner_read_bay = b
        .transition(
            "InnerReadBay",
            (ReadArc::new(bay).named("x"), AskFiring),
            (),
            move |_: &u32, _info: FiringInfo| -> Result<(), PlannedFailure> {
                match h_read.park(false) {
                    FunctionAction::Succeed => Ok(()),
                    FunctionAction::Fail => Err(PlannedFailure("carried read fail")),
                }
            },
        )
        .waits_for_launch()
        .auto_concurrency(2)
        .id();

    let retry_attempts: Arc<Mutex<HashMap<FiringId, u32>>> = Arc::default();
    let inner_retry = b
        .transition(
            "InnerRetry",
            (
                TakeArc::new(notes).named("x"),
                Param::<bool>::named("fail_retry"),
                AskFiring,
            ),
            (bay.named("x").passing_on("x"),),
            move |x: Lent<u32>,
                  fail_retry: bool,
                  info: FiringInfo|
                  -> Result<(PassOn<u32>,), PlannedFailure> {
                let attempt = {
                    let mut map = retry_attempts
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    let entry = map.entry(info.id()).or_insert(0);
                    *entry += 1;
                    *entry
                };
                if attempt == 1 || (fail_retry && attempt == 2) {
                    Err(PlannedFailure("carried retry planned"))
                } else {
                    Ok((x.pass_on(),))
                }
            },
        )
        .inline()
        .tries(3)
        .wait_between_tries(Timing::after(Parameter::named("retry_wait")))
        .id();

    let mut cabin = b.build().expect("carrier cabin builds");
    cabin.check_kept_answers(true);
    cabin.record_events(true);
    returns.attach(&mut cabin);
    let net_id = cabin.id();
    threaded.insert((net_id, inner_work));
    threaded.insert((net_id, inner_read_bay));

    let ids = CarriedInnerIds {
        net_id,
        bay,
        notes,
        ts: [inner_load, inner_work, inner_read_bay, inner_retry],
        reserved_ts: [inner_work, inner_read_bay],
    };
    (Carrier { tag, cabin }, ids)
}

struct CarriedFixture {
    outer: Net,
    _hand: ManualTime,
    yard: PlaceRef<Carrier>,
    cargo: PlaceRef<u32>,
    outer_ts: [TransitionId; 8],
    outer_reserved_ts: [TransitionId; 3],
    take_consume: TransitionId,
    take_pass_on: TransitionId,
    take_cancel_reserved: TransitionId,
    read_carrier: TransitionId,
    reach_write: TransitionId,
    reach_swap: TransitionId,
    reach_remove_and_note: TransitionId,
    reach_board_lent: TransitionId,
    inner_meta: HashMap<NetId, CarriedInnerIds>,
    next_tag: u32,
    audit: DeepAudit,
    /// Shared error slot recording any violation detected inside
    /// `ReachWrite`'s transition function.
    reach_function_violation: Arc<Mutex<Option<String>>>,
}

fn build_carried_fixture(hub: &Arc<GateHub>, returns: &ReturnChannel) -> CarriedFixture {
    let hand = ManualTime::new(start_time());
    let reach_function_violation: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let mut threaded = HashSet::new();
    let mut inner_meta = HashMap::new();
    let (c1, ids1) = build_carrier(1, 1, hub, returns, &mut threaded);
    let (c2, ids2) = build_carrier(2, 2, hub, returns, &mut threaded);
    inner_meta.insert(ids1.net_id, ids1);
    inner_meta.insert(ids2.net_id, ids2);

    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start_time()).source(hand.clone()));
    b.exposed();
    let yard = b.place_nested::<Carrier>("Yard");
    let cargo = b.place::<u32>("Cargo");
    let scrapped = b.place::<u32>("Scrapped");
    b.seed(yard, [c1, c2]);
    b.seed(cargo, [100, 101]);
    b.param("reach_write_count", 1u32);
    b.param("cancel_fail", false);

    // 1. Non-pass_on taker (consumes carrier).
    let take_consume = b
        .transition(
            "TakeConsume",
            (TakeArc::new(yard).named("c"),),
            (scrapped.named("tag"),),
            |c: Lent<Carrier>| (c.tag,),
        )
        .inline()
        .id();

    // 2. pass_on taker (gated + waits_for_launch).
    let h_pass = Arc::clone(hub);
    let take_pass_on = b
        .transition(
            "TakePassOn",
            (TakeArc::new(yard).named("c"), AskFiring),
            (yard.named("c").passing_on("c"),),
            move |c: Lent<Carrier>,
                  _info: FiringInfo|
                  -> Result<(PassOn<Carrier>,), PlannedFailure> {
                match h_pass.park(true) {
                    FunctionAction::Succeed => Ok((c.pass_on(),)),
                    FunctionAction::Fail => Err(PlannedFailure("pass_on fail")),
                }
            },
        )
        .waits_for_launch()
        .auto_concurrency(2)
        .id();

    // 3. cancels_reserved taker (inline, conditionally fails to test rule 20).
    let take_cancel_reserved = b
        .transition(
            "TakeCancelReserved",
            (
                TakeArc::new(yard).cancels_reserved().named("c"),
                Param::<bool>::named("cancel_fail"),
            ),
            (yard.named("c").passing_on("c"),),
            |c: Lent<Carrier>, cancel_fail: bool| -> Result<(PassOn<Carrier>,), PlannedFailure> {
                if cancel_fail {
                    Err(PlannedFailure("cancel_reserved planned fail"))
                } else {
                    Ok((c.pass_on(),))
                }
            },
        )
        .inline()
        .id();

    // 4. Reader (gated + waits_for_launch).
    let h_read = Arc::clone(hub);
    let read_carrier = b
        .transition(
            "ReadCarrier",
            (ReadArc::new(yard).named("c"), AskFiring),
            (),
            move |_: &Carrier, _info: FiringInfo| -> Result<(), PlannedFailure> {
                match h_read.park(true) {
                    FunctionAction::Succeed => Ok(()),
                    FunctionAction::Fail => Err(PlannedFailure("read carrier fail")),
                }
            },
        )
        .waits_for_launch()
        .auto_concurrency(2)
        .id();

    // 5. ReachWrite: reserves room for 2 in capacity-3 Bay, checks held room
    //    and inner enabling inside the transition function (exercising
    //    `forget_held` when the hold lapses even if 0 tokens are written!).
    let h_rw = Arc::clone(hub);
    let viol = Arc::clone(&reach_function_violation);
    let reach_write = b
        .transition(
            "ReachWrite",
            (
                TakeArc::new(yard)
                    .reaching([Reach::new("Bay").at_most(2)])
                    .named("c"),
                Param::<u32>::named("reach_write_count"),
                AskFiring,
            ),
            (yard.named("c").passing_on("c"),),
            move |c: Lent<Carrier>,
                  write_count: u32,
                  _info: FiringInfo|
                  -> Result<(PassOn<Carrier>,), ReachFunctionError> {
                {
                    let nets = c.nets();
                    let cabin = &nets[0].1;
                    let bay = cabin.place_ref::<u32>("Bay").expect("Bay port");
                    let holding = cabin.holding(bay.id());
                    if holding.coming < 2 || holding.held > 3 {
                        *viol.lock().unwrap_or_else(PoisonError::into_inner) = Some(format!(
                            "ReachWrite function saw invalid Bay holding: {holding:?}"
                        ));
                    }
                    // Populate cabin's kept answers under active held_room!
                    // Because present >= 1 and coming >= 2, room must be 0, so
                    // InnerLoad (which puts into Bay) must not be enabled.
                    let inner_load = cabin.transition_named("InnerLoad").expect("InnerLoad");
                    if holding.room == Some(0)
                        && cabin
                            .transition_status(inner_load)
                            .is_some_and(|status| status.enabled || status.enabling_degree != 0)
                    {
                        *viol.lock().unwrap_or_else(PoisonError::into_inner) = Some(format!(
                            "InnerLoad enabled despite zero room under outer reach: holding={holding:?}"
                        ));
                    }
                }
                match h_rw.park(true) {
                    FunctionAction::Fail => return Err(ReachFunctionError::Planned("reach_write fail")),
                    FunctionAction::Succeed => {}
                }
                {
                    let nets = c.nets();
                    let cabin = &nets[0].1;
                    let bay = cabin.place_ref::<u32>("Bay").expect("Bay port");
                    for i in 0..write_count.min(2) {
                        cabin.put(bay, 500 + i)?;
                    }
                }
                Ok((c.pass_on(),))
            },
        )
        .waits_for_launch()
        .auto_concurrency(2)
        .id();

    // 6. ReachSwap: puts 1 and removes 1 in Bay (reserves 0 room; works when Bay is full).
    let reach_swap = b
        .transition(
            "ReachSwap",
            (TakeArc::new(yard)
                .reaching([Reach::new("Bay").count(1).removes(1)])
                .named("c"),),
            (yard.named("c").passing_on("c"),),
            |c: Lent<Carrier>| -> Result<(PassOn<Carrier>,), NetError> {
                {
                    let nets = c.nets();
                    let cabin = &nets[0].1;
                    let bay = cabin.place_ref::<u32>("Bay").expect("Bay port");
                    let mut read_tokens = BTreeSet::new();
                    for fl in cabin.firings_in_flight() {
                        for tok in fl.tokens {
                            if tok.place == bay.id() {
                                read_tokens.insert(tok.id);
                            }
                        }
                    }
                    for fl in cabin.firings_reserved() {
                        for tok in fl.tokens {
                            if tok.place == bay.id() {
                                read_tokens.insert(tok.id);
                            }
                        }
                    }
                    for fl in cabin.firings_between_tries() {
                        for tok in fl.tokens {
                            if tok.place == bay.id() {
                                read_tokens.insert(tok.id);
                            }
                        }
                    }
                    let victim = cabin
                        .tokens(bay.id())
                        .map(|(id, _)| id)
                        .find(|id| !read_tokens.contains(id))
                        .expect("at least one removable token in Bay");
                    cabin.remove(bay, victim)?;
                    cabin.put(bay, 777)?;
                }
                Ok((c.pass_on(),))
            },
        )
        .inline()
        .id();

    // 7. ReachRemoveAndNote: removes 1..=2 from Bay and puts 0..=1 into Notes.
    let reach_remove_and_note = b
        .transition(
            "ReachRemoveAndNote",
            (TakeArc::new(yard)
                .reaching([
                    Reach::new("Bay").removes_at_least(1).removes_at_most(2),
                    Reach::new("Notes").at_most(1),
                ])
                .named("c"),),
            (yard.named("c").passing_on("c"),),
            |c: Lent<Carrier>| -> Result<(PassOn<Carrier>,), NetError> {
                {
                    let nets = c.nets();
                    let cabin = &nets[0].1;
                    let bay = cabin.place_ref::<u32>("Bay").expect("Bay port");
                    let notes = cabin.place_ref::<u32>("Notes").expect("Notes port");
                    let mut read_tokens = BTreeSet::new();
                    for fl in cabin.firings_in_flight() {
                        for tok in fl.tokens {
                            if tok.place == bay.id() {
                                read_tokens.insert(tok.id);
                            }
                        }
                    }
                    for fl in cabin.firings_reserved() {
                        for tok in fl.tokens {
                            if tok.place == bay.id() {
                                read_tokens.insert(tok.id);
                            }
                        }
                    }
                    for fl in cabin.firings_between_tries() {
                        for tok in fl.tokens {
                            if tok.place == bay.id() {
                                read_tokens.insert(tok.id);
                            }
                        }
                    }
                    let victim = cabin
                        .tokens(bay.id())
                        .map(|(id, _)| id)
                        .find(|id| !read_tokens.contains(id))
                        .expect("at least one removable token in Bay");
                    let val = *cabin.remove(bay, victim)?;
                    cabin.put(notes, val)?;
                }
                Ok((c.pass_on(),))
            },
        )
        .inline()
        .id();

    // 8. ReachBoardLent: moves a Cargo token into Bay via put_lent (reserves room for 1).
    let reach_board_lent = b
        .transition(
            "ReachBoardLent",
            (
                TakeArc::new(cargo).named("cargo"),
                TakeArc::new(yard)
                    .reaching([Reach::new("Bay").passing_on("cargo")])
                    .named("c"),
            ),
            (yard.named("c").passing_on("c"),),
            |item: Lent<u32>, c: Lent<Carrier>| -> Result<(PassOn<Carrier>,), NetError> {
                {
                    let nets = c.nets();
                    let cabin = &nets[0].1;
                    let bay = cabin.place_ref::<u32>("Bay").expect("Bay port");
                    cabin.put_lent(bay, item)?;
                }
                Ok((c.pass_on(),))
            },
        )
        .inline()
        .id();

    let mut outer = b.build().expect("carried outer net builds");
    outer.check_kept_answers(true);
    outer.record_events(true);
    returns.attach(&mut outer);
    let outer_id = outer.id();

    let mut audit = DeepAudit::new(outer_id);
    for key in threaded {
        audit.threaded_transitions.insert(key);
    }
    audit.register_threaded(outer_id, take_pass_on);
    audit.register_threaded(outer_id, read_carrier);
    audit.register_threaded(outer_id, reach_write);

    CarriedFixture {
        outer,
        _hand: hand,
        yard,
        cargo,
        outer_ts: [
            take_consume,
            take_pass_on,
            take_cancel_reserved,
            read_carrier,
            reach_write,
            reach_swap,
            reach_remove_and_note,
            reach_board_lent,
        ],
        outer_reserved_ts: [take_pass_on, read_carrier, reach_write],
        take_consume,
        take_pass_on,
        take_cancel_reserved,
        read_carrier,
        reach_write,
        reach_swap,
        reach_remove_and_note,
        reach_board_lent,
        inner_meta,
        next_tag: 3,
        audit,
        reach_function_violation,
    }
}

/// Counts tokens in `bay` of `cabin` that are not currently read by any active
/// firing (in-flight, reserved, or between-tries) of `cabin`.
fn removable_in_bay(cabin: &Net, bay: PlaceId) -> usize {
    let mut read_tokens = BTreeSet::new();
    for fl in cabin.firings_in_flight() {
        for tok in fl.tokens {
            if tok.place == bay {
                read_tokens.insert(tok.id);
            }
        }
    }
    for fl in cabin.firings_reserved() {
        for tok in fl.tokens {
            if tok.place == bay {
                read_tokens.insert(tok.id);
            }
        }
    }
    for fl in cabin.firings_between_tries() {
        for tok in fl.tokens {
            if tok.place == bay {
                read_tokens.insert(tok.id);
            }
        }
    }
    cabin
        .tokens(bay)
        .filter(|(id, _)| !read_tokens.contains(id))
        .count()
}

/// Returns the set of `Yard` tokens currently being read by an outer firing
/// (reserved, in flight, or between tries).
fn yard_tokens_being_read(outer: &Net, yard: PlaceId) -> BTreeSet<TokenId> {
    let mut read = BTreeSet::new();
    for fl in outer.firings_in_flight() {
        for tok in fl.tokens {
            if tok.place == yard && tok.does == petritype::Does::Read {
                read.insert(tok.id);
            }
        }
    }
    for fl in outer.firings_reserved() {
        for tok in fl.tokens {
            if tok.place == yard && tok.does == petritype::Does::Read {
                read.insert(tok.id);
            }
        }
    }
    for fl in outer.firings_between_tries() {
        for tok in fl.tokens {
            if tok.place == yard && tok.does == petritype::Does::Read {
                read.insert(tok.id);
            }
        }
    }
    read
}

/// Active firing count on an outer transition (in-flight + reserved + between-tries).
fn outer_active_count(outer: &Net, t: TransitionId) -> usize {
    outer
        .firings_in_flight()
        .iter()
        .filter(|f| f.transition == t)
        .count()
        + outer
            .firings_reserved()
            .iter()
            .filter(|f| f.transition == t)
            .count()
        + outer
            .firings_between_tries()
            .iter()
            .filter(|f| f.transition == t)
            .count()
}

fn check_carried_invariants(
    f: &mut CarriedFixture,
    hub: &GateHub,
    outer_prev: &mut BTreeMap<PlaceId, u32>,
    inner_prevs: &mut HashMap<NetId, BTreeMap<PlaceId, u32>>,
    ended_returns: Option<&[Firing]>,
    label: &str,
) -> Result<(), TestCaseError> {
    // 0. Check no invariant violation occurred inside ReachWrite's
    //    transition function.
    if let Some(msg) = f
        .reach_function_violation
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
    {
        return Err(TestCaseError::fail(format!("{label}: {msg}")));
    }

    let ended_events = f.audit.process_events(&mut f.outer, hub, label)?;
    let cancel_reserved_landed = ended_events.iter().any(|(k, is_inner_cancel, trans)| {
        !*is_inner_cancel && k.path.is_empty() && *trans == Some(f.take_cancel_reserved)
    });
    if let Some(returned) = ended_returns {
        let may_wait = !f.outer.abandoned().is_empty();
        let allowed = (cancel_reserved_landed, may_wait);
        check_ended_return_list(returned, &ended_events, allowed, label)?;
    }

    // 1. Place limits and kept checks on outer net.
    check_place_limits(&f.outer, outer_prev, &format!("{label}/outer"))?;
    exercise_kept_checks(&f.outer, &format!("{label}/outer"))?;

    // 2. Inspect every carrier currently at rest in Yard.
    let read_yard = yard_tokens_being_read(&f.outer, f.yard.id());
    let yard_tokens: Vec<TokenId> = f.outer.tokens(f.yard.id()).map(|(id, _)| id).collect();

    let mut any_free_for_consume = false;
    let mut any_free_for_pass_on = false;
    let mut any_free_for_read = false;
    let mut any_free_for_reach_write = false;
    let mut any_free_for_reach_remove = false;
    let mut any_free_for_reach_board = false;

    let mut rest_in_flight = 0usize;
    let mut rest_reserved = 0usize;
    let mut rest_between = 0usize;
    let mut rest_abandoned = 0usize;

    for &tok in &yard_tokens {
        let nets = f
            .outer
            .nested(f.yard.id(), tok)
            .expect("Yard is nested and holds tok");
        prop_assert_eq!(nets.len(), 1);
        prop_assert_eq!(nets[0].0, "cabin");
        let cabin = nets[0].1;
        let cid = cabin.id();
        let meta = f.inner_meta.get(&cid).expect("carrier registered");

        // Shared clock.
        prop_assert_eq!(
            f.outer.now(),
            cabin.now(),
            "{}: carrier {:?} clock diverged from outer",
            label,
            cid
        );

        // Inner limits, summary, and kept checks.
        let prev = inner_prevs.entry(cid).or_default();
        check_place_limits(cabin, prev, &format!("{label}/carrier({cid:?})"))?;
        check_leaf_summary(cabin, &format!("{label}/carrier({cid:?})"))?;
        exercise_kept_checks(cabin, &format!("{label}/carrier({cid:?})"))?;

        let s = cabin.in_flight_summary();
        rest_in_flight += s.in_flight;
        rest_reserved += s.reserved;
        rest_between += s.between_tries;
        rest_abandoned += s.abandoned;

        let being_read = read_yard.contains(&tok);
        let has_in_flight = s.in_flight > 0;
        let has_waiting = s.reserved > 0 || s.between_tries > 0;
        let bay_room = cabin.holding(meta.bay.id()).room.unwrap_or(0);
        let bay_removable = removable_in_bay(cabin, meta.bay.id());

        if !being_read && !has_in_flight && !has_waiting {
            any_free_for_consume = true;
        }
        if !being_read && !has_in_flight {
            any_free_for_pass_on = true;
            if bay_room >= 2 {
                any_free_for_reach_write = true;
            }
            if bay_removable >= 1 {
                any_free_for_reach_remove = true;
            }
            if bay_room >= 1 {
                any_free_for_reach_board = true;
            }
        }
        if !has_in_flight {
            any_free_for_read = true;
        }
    }

    // 3. Exact busy-token & reach eligibility oracle against live enabling_degree.
    //    While any abandoned transition function (outer or inner) is still
    //    running or unswept, it may still hold an `Arc` share of a carrier
    //    token or an inner Bay token (`is_read == true`), so exact equality
    //    holds whenever no abandoned functions remain anywhere in the tree,
    //    and soundness (`actual => expected`) always holds.
    let no_abandoned = f.outer.in_flight_summary().abandoned == 0;
    let auto_room = |t: TransitionId, cap: usize| outer_active_count(&f.outer, t) < cap;
    let check_elig = |actual: bool, expected: bool, name: &str| -> Result<(), TestCaseError> {
        if no_abandoned {
            prop_assert_eq!(actual, expected, "{}: {} eligibility mismatch", label, name);
        } else {
            prop_assert!(
                !actual || expected,
                "{}: {} launchable when oracle says forbidden (abandoned present)",
                label,
                name
            );
        }
        Ok(())
    };
    check_elig(
        f.outer
            .transition_status(f.take_consume)
            .unwrap()
            .enabling_degree
            > 0,
        any_free_for_consume && auto_room(f.take_consume, 1),
        "TakeConsume",
    )?;
    check_elig(
        f.outer
            .transition_status(f.take_pass_on)
            .unwrap()
            .enabling_degree
            > 0,
        any_free_for_pass_on && auto_room(f.take_pass_on, 2),
        "TakePassOn",
    )?;
    check_elig(
        f.outer
            .transition_status(f.take_cancel_reserved)
            .unwrap()
            .enabling_degree
            > 0,
        any_free_for_pass_on && auto_room(f.take_cancel_reserved, 1),
        "TakeCancelReserved",
    )?;
    check_elig(
        f.outer
            .transition_status(f.read_carrier)
            .unwrap()
            .enabling_degree
            > 0,
        any_free_for_read && auto_room(f.read_carrier, 2),
        "ReadCarrier",
    )?;
    check_elig(
        f.outer
            .transition_status(f.reach_write)
            .unwrap()
            .enabling_degree
            > 0,
        any_free_for_reach_write && auto_room(f.reach_write, 2),
        "ReachWrite",
    )?;
    check_elig(
        f.outer
            .transition_status(f.reach_swap)
            .unwrap()
            .enabling_degree
            > 0,
        any_free_for_reach_remove && auto_room(f.reach_swap, 1),
        "ReachSwap",
    )?;
    check_elig(
        f.outer
            .transition_status(f.reach_remove_and_note)
            .unwrap()
            .enabling_degree
            > 0,
        any_free_for_reach_remove && auto_room(f.reach_remove_and_note, 1),
        "ReachRemoveAndNote",
    )?;
    let has_cargo = f.outer.count(f.cargo.id()) > 0;
    check_elig(
        f.outer
            .transition_status(f.reach_board_lent)
            .unwrap()
            .enabling_degree
            > 0,
        has_cargo && any_free_for_reach_board && auto_room(f.reach_board_lent, 1),
        "ReachBoardLent",
    )?;

    // 4. For any carrier currently read by an outer firing, nested_scope must be refused.
    for &tok in &read_yard {
        let err = f.outer.nested_scope(f.yard.id(), tok, |_| ()).unwrap_err();
        prop_assert!(
            matches!(err, NetError::BeingRead { .. }),
            "{}: expected BeingRead on nested_scope for read carrier {:?}, got {:?}",
            label,
            tok,
            err
        );
    }

    // 5. When no outer firing currently holds a taken carrier, outer.in_flight_summary()
    //    must equal outer's own counts + sum of carriers at rest in Yard.
    let outer_taken_carriers =
        outer_active_count(&f.outer, f.take_pass_on) + outer_active_count(&f.outer, f.reach_write);
    let os = f.outer.in_flight_summary();
    let own_in_flight = f.outer.firings_in_flight().len();
    let own_reserved = f.outer.firings_reserved().len();
    let own_between = f.outer.firings_between_tries().len();
    let own_abandoned = f.outer.abandoned().len();
    if outer_taken_carriers == 0 {
        prop_assert_eq!(
            os.in_flight,
            own_in_flight + rest_in_flight,
            "{}: outer summary in_flight",
            label
        );
        prop_assert_eq!(
            os.reserved,
            own_reserved + rest_reserved,
            "{}: outer summary reserved",
            label
        );
        prop_assert_eq!(
            os.between_tries,
            own_between + rest_between,
            "{}: outer summary between_tries",
            label
        );
        prop_assert_eq!(
            os.abandoned,
            own_abandoned + rest_abandoned,
            "{}: outer summary abandoned",
            label
        );
    } else {
        prop_assert!(os.in_flight >= own_in_flight + rest_in_flight);
        prop_assert!(os.reserved >= own_reserved + rest_reserved);
        prop_assert!(os.between_tries >= own_between + rest_between);
    }

    Ok(())
}

fn pick_yard_token(outer: &Net, yard: PlaceId, slot: u8) -> Option<(TokenId, NetId)> {
    let tokens: Vec<TokenId> = outer.tokens(yard).map(|(id, _)| id).collect();
    if tokens.is_empty() {
        return None;
    }
    let tok = tokens[(slot as usize) % tokens.len()];
    let cid = outer.nested(yard, tok)?.first()?.1.id();
    Some((tok, cid))
}

fn run_carried_case(ops: Vec<CarriedOp>) -> Result<(), TestCaseError> {
    let hub = GateHub::new();
    let _guard = GateGuard::new(Arc::clone(&hub));
    let returns = ReturnChannel::new();
    let mut f = build_carried_fixture(&hub, &returns);
    let mut outer_prev = BTreeMap::new();
    let mut inner_prevs = HashMap::new();

    check_carried_invariants(
        &mut f,
        &hub,
        &mut outer_prev,
        &mut inner_prevs,
        None,
        "init",
    )?;

    for (idx, op) in ops.into_iter().enumerate() {
        let label = format!("step {idx} ({op:?})");
        let mut ended_returns: Option<Vec<Firing>> = None;

        match op {
            CarriedOp::InjectCarrier(initial_bay) => {
                if f.outer.count(f.yard.id()) < 4 {
                    let tag = f.next_tag;
                    f.next_tag += 1;
                    let (carrier, ids) = build_carrier(
                        tag,
                        initial_bay,
                        &hub,
                        &returns,
                        &mut f.audit.threaded_transitions,
                    );
                    let cid = ids.net_id;
                    f.inner_meta.insert(cid, ids);
                    let _ = f.outer.try_put(f.yard, carrier);
                }
            }
            CarriedOp::InjectCargo(v) => {
                if f.outer.count(f.cargo.id()) < 6 {
                    let _ = f.outer.try_put(f.cargo, v);
                }
            }
            CarriedOp::OuterFire(which) => {
                let t = f.outer_ts[(which as usize) % f.outer_ts.len()];
                let _ = f.outer.fire_with(t, ROOM);
            }
            CarriedOp::OuterLaunch(which) => {
                let t = f.outer_reserved_ts[(which as usize) % f.outer_reserved_ts.len()];
                let _ = f.outer.launch_with(t, Value::None, ROOM);
            }
            CarriedOp::OuterCancel(which) => {
                let t = f.outer_reserved_ts[(which as usize) % f.outer_reserved_ts.len()];
                let _ = f.outer.cancel(t);
            }
            CarriedOp::DeepFire => {
                let _ = f.outer.fire_with(None, ROOM);
            }
            CarriedOp::OuterStep => {
                let _ = f.outer.step_with(ROOM);
            }
            CarriedOp::InnerPutNotes { slot, val } => {
                if let Some((tok, cid)) = pick_yard_token(&f.outer, f.yard.id(), slot) {
                    let notes = f.inner_meta[&cid].notes;
                    let _ = f.outer.nested_scope(f.yard.id(), tok, |nets| {
                        if nets[0].1.count(notes.id()) < 5 {
                            let _ = nets[0].1.try_put(notes, val);
                        }
                    });
                }
            }
            CarriedOp::InnerPutBay { slot, val } => {
                if let Some((tok, cid)) = pick_yard_token(&f.outer, f.yard.id(), slot) {
                    let bay = f.inner_meta[&cid].bay;
                    let _ = f.outer.nested_scope(f.yard.id(), tok, |nets| {
                        let _ = nets[0].1.try_put(bay, val);
                    });
                }
            }
            CarriedOp::InnerRemoveBay { slot } => {
                if let Some((tok, cid)) = pick_yard_token(&f.outer, f.yard.id(), slot) {
                    let bay = f.inner_meta[&cid].bay;
                    let _ = f.outer.nested_scope(f.yard.id(), tok, |nets| {
                        let first = nets[0].1.tokens(bay.id()).next().map(|(btok, _)| btok);
                        if let Some(btok) = first {
                            let _ = nets[0].1.remove(bay.id(), btok);
                        }
                    });
                }
            }
            CarriedOp::InnerFire { slot, trans } => {
                if let Some((tok, cid)) = pick_yard_token(&f.outer, f.yard.id(), slot) {
                    let t = f.inner_meta[&cid].ts[(trans as usize) % 4];
                    let _ = f.outer.nested_scope(f.yard.id(), tok, |nets| {
                        let _ = nets[0].1.fire_with(t, ROOM);
                    });
                }
            }
            CarriedOp::InnerLaunch { slot, trans } => {
                if let Some((tok, cid)) = pick_yard_token(&f.outer, f.yard.id(), slot) {
                    let t = f.inner_meta[&cid].reserved_ts[(trans as usize) % 2];
                    let _ = f.outer.nested_scope(f.yard.id(), tok, |nets| {
                        let _ = nets[0].1.launch_with(t, Value::None, ROOM);
                    });
                }
            }
            CarriedOp::InnerCancel { slot, trans } => {
                if let Some((tok, cid)) = pick_yard_token(&f.outer, f.yard.id(), slot) {
                    let t = f.inner_meta[&cid].reserved_ts[(trans as usize) % 2];
                    let _ = f.outer.nested_scope(f.yard.id(), tok, |nets| {
                        let _ = nets[0].1.cancel(t);
                    });
                }
            }
            CarriedOp::ReleaseOuter { slot, fail } => {
                let action = if fail {
                    FunctionAction::Fail
                } else {
                    FunctionAction::Succeed
                };
                if hub.release_matching(slot as usize, action, |w| w.is_outer) {
                    returns.wait_one();
                }
            }
            CarriedOp::ReleaseInner { slot, fail } => {
                let action = if fail {
                    FunctionAction::Fail
                } else {
                    FunctionAction::Succeed
                };
                if hub.release_matching(slot as usize, action, |w| !w.is_outer) {
                    returns.wait_one();
                }
            }
            CarriedOp::Advance => {
                let _ = f.outer.advance();
            }
            CarriedOp::AdvanceBy(ms) => {
                let _ = f.outer.advance_by(Duration::from_millis(u64::from(ms)));
            }
            CarriedOp::SetStepping(choice) => {
                f.outer
                    .set_stepping(f.yard.id(), stepping_from(choice))
                    .expect("nested place accepts stepping");
            }
            CarriedOp::SetOuterParams {
                write_count,
                cancel_fail,
            } => {
                let _ = f
                    .outer
                    .set_param("reach_write_count", u32::from(write_count % 3));
                let _ = f.outer.set_param("cancel_fail", cancel_fail);
            }
            CarriedOp::SetInnerParams {
                slot,
                retry_wait_ms,
                fail_retry,
            } => {
                if let Some((tok, _)) = pick_yard_token(&f.outer, f.yard.id(), slot) {
                    let _ = f.outer.nested_scope(f.yard.id(), tok, |nets| {
                        let _ = nets[0].1.set_param(
                            "retry_wait",
                            Duration::from_millis(u64::from(retry_wait_ms)),
                        );
                        let _ = nets[0].1.set_param("fail_retry", fail_retry);
                    });
                }
            }
            CarriedOp::CatchUpDeep => {
                let ended = f.outer.catch_up_deep().unwrap();
                for firing in &ended {
                    prop_assert!(firing.outcome().is_some(), "{}: {:?}", label, firing);
                    if firing.net() == f.outer.id() {
                        prop_assert!(firing.path().is_empty());
                    } else {
                        prop_assert_eq!(firing.path().len(), 1);
                        let path_ok = matches!(
                            &firing.path()[0],
                            PathStep::Token { place, net, .. }
                                if *place == f.yard.id() && net == "cabin"
                        );
                        prop_assert!(
                            path_ok,
                            "{}: unexpected carried path {:?}",
                            label,
                            firing.path()
                        );
                        prop_assert_eq!(firing.nested_ids(), &[firing.net()]);
                    }
                }
                ended_returns = Some(ended);
            }
            CarriedOp::CancelInFlight => {
                let ended = f.outer.cancel_in_flight();
                for firing in &ended {
                    if firing.net() == f.outer.id() {
                        prop_assert!(firing.path().is_empty());
                    } else {
                        prop_assert_eq!(firing.path().len(), 1);
                        let path_ok = matches!(
                            &firing.path()[0],
                            PathStep::Token { place, net, .. }
                                if *place == f.yard.id() && net == "cabin"
                        );
                        prop_assert!(
                            path_ok,
                            "{}: unexpected cancelled carried path {:?}",
                            label,
                            firing.path()
                        );
                        prop_assert_eq!(firing.nested_ids(), &[firing.net()]);
                    }
                }
                // Outer net itself has nothing in flight, reserved, or between tries,
                // and nothing in flight remains at any depth. Inside carried nets,
                // reserved/between-tries firings are cancelled too unless an abandoned
                // outer transition function still holds a reference to that
                // carrier token.
                let os = f.outer.in_flight_summary();
                prop_assert_eq!(os.in_flight, 0, "{}: post-cancel in_flight != 0", label);
                prop_assert!(
                    f.outer.firings_reserved().is_empty(),
                    "{}: post-cancel outer reserved not empty",
                    label
                );
                prop_assert!(
                    f.outer.firings_between_tries().is_empty(),
                    "{}: post-cancel outer between_tries not empty",
                    label
                );
                if f.outer.abandoned().is_empty() {
                    prop_assert_eq!(os.reserved, 0, "{}: post-cancel reserved != 0", label);
                    prop_assert_eq!(
                        os.between_tries,
                        0,
                        "{}: post-cancel between_tries != 0",
                        label
                    );
                }
                // What still waits in a carrier had its cancel asked and was
                // handed back, unless its deadline had passed.
                for (tok, _) in f.outer.tokens(f.yard.id()) {
                    let cabin = f.outer.nested(f.yard.id(), tok).expect("a carrier")[0].1;
                    let reserved = cabin.firings_reserved().into_iter().map(|it| it.firing);
                    let between = cabin.firings_between_tries().into_iter();
                    let between = between
                        .filter(|it| it.deadline_at.is_none_or(|at| cabin.now() < at))
                        .map(|it| it.firing);
                    for left in reserved.chain(between) {
                        prop_assert!(
                            ended
                                .iter()
                                .any(|it| (it.net(), it.id()) == (cabin.id(), left)),
                            "{}: {:?} waits and was not handed back",
                            label,
                            left
                        );
                    }
                }
                ended_returns = Some(ended);
            }
            CarriedOp::SweepInner { slot } => {
                if let Some((tok, _)) = pick_yard_token(&f.outer, f.yard.id(), slot) {
                    let _ = f.outer.nested_scope(f.yard.id(), tok, |nets| {
                        let _ = nets[0].1.catch_up().unwrap();
                    });
                }
            }
        }

        check_carried_invariants(
            &mut f,
            &hub,
            &mut outer_prev,
            &mut inner_prevs,
            ended_returns.as_deref(),
            &label,
        )?;
    }

    // Final deterministic drain and cleanup verification.
    let cancelled = f.outer.cancel_in_flight();
    check_carried_invariants(
        &mut f,
        &hub,
        &mut outer_prev,
        &mut inner_prevs,
        Some(&cancelled),
        "final cancel_in_flight",
    )?;
    let released = hub.release_all(FunctionAction::Succeed);
    returns.wait_n(released);
    // Now that abandoned outer functions have dropped their references to
    // carriers, a second cancel_in_flight cancels any inner
    // reserved/between-tries firings that stood inside those carriers while
    // the abandoned functions ran.
    let cancelled_after = f.outer.cancel_in_flight();
    check_carried_invariants(
        &mut f,
        &hub,
        &mut outer_prev,
        &mut inner_prevs,
        Some(&cancelled_after),
        "final cancel_in_flight after release",
    )?;
    let caught = f.outer.catch_up_deep().unwrap();
    check_carried_invariants(
        &mut f,
        &hub,
        &mut outer_prev,
        &mut inner_prevs,
        Some(&caught),
        "final catch_up_deep",
    )?;
    let tokens: Vec<TokenId> = f.outer.tokens(f.yard.id()).map(|(id, _)| id).collect();
    for tok in tokens {
        f.outer
            .nested_scope(f.yard.id(), tok, |nets| {
                let _ = nets[0].1.catch_up().unwrap();
            })
            .expect("carrier no longer read after cancel");
    }
    check_carried_invariants(
        &mut f,
        &hub,
        &mut outer_prev,
        &mut inner_prevs,
        None,
        "final inner sweep",
    )?;
    let final_sum = f.outer.in_flight_summary();
    prop_assert_eq!(final_sum.in_flight, 0);
    prop_assert_eq!(final_sum.reserved, 0);
    prop_assert_eq!(final_sum.between_tries, 0);
    prop_assert_eq!(final_sum.abandoned, 0);
    Ok(())
}

// =============================================================================
// Property 3: Nested serde save/restore/duplicate/marking round-trip
// =============================================================================

#[cfg(feature = "serde")]
mod nested_serde {
    use std::error::Error;

    use petritype::serde_json::Value as JsonValue;
    use petritype::{
        BuildError, Firing, Launch, Lent, Net, NetBuilder, NetError, Param, Params, PassOn,
        PathStep, PlaceId, Reach, Stepping, TakeArc, Templates,
    };
    use proptest::prelude::*;

    use super::{check_place_limits, exercise_kept_checks};
    use crate::common::config;

    type BoxedError = Box<dyn Error + Send + Sync>;

    #[derive(Debug, Clone)]
    enum SerdeOp {
        InjectPod(u64),
        InjectCargo(u64),
        DeepFire,
        SetStationShift(u64),
        SetPodBonus(u64),
    }

    fn arb_serde_op() -> impl Strategy<Value = SerdeOp> {
        prop_oneof![
            2 => (1u64..10).prop_map(SerdeOp::InjectPod),
            3 => (1u64..50).prop_map(SerdeOp::InjectCargo),
            8 => Just(SerdeOp::DeepFire),
            2 => (1u64..8).prop_map(SerdeOp::SetStationShift),
            2 => (1u64..8).prop_map(SerdeOp::SetPodBonus),
        ]
    }

    fn build_templates() -> Templates {
        let mut pods = Templates::new();
        pods.register("Pod", |params: &Params| -> Result<Net, BuildError> {
            let bonus = params.get("bonus").and_then(JsonValue::as_u64).unwrap_or(1);
            let mut b = NetBuilder::new();
            let bay = b.place::<u64>("Bay");
            let out = b.place::<u64>("Out");
            b.serializable(bay);
            b.serializable(out);
            b.port(bay);
            b.port(out);
            b.capacity(bay, 3);
            b.serializable_param("bonus", bonus);
            b.transition(
                "PodProcess",
                (TakeArc::new(bay).named("x"), Param::<u64>::named("bonus")),
                (out.named("out"),),
                |x: Lent<u64>, bonus: u64| (*x + bonus,),
            )
            .inline();
            b.build()
        });

        let mut stations = pods.clone();
        let pods_for_station = pods.clone();
        stations.register(
            "Station",
            move |params: &Params| -> Result<Net, BuildError> {
                let shift = params.get("shift").and_then(JsonValue::as_u64).unwrap_or(2);
                let mut b = NetBuilder::new();
                let port_in = b.place_nested::<Net>("In");
                let work = b.place_nested::<Net>("Work");
                let port_out = b.place_nested::<Net>("Out");
                for p in [port_in, work, port_out] {
                    b.serializable(p);
                }
                b.port(port_in);
                b.port(port_out);
                b.serializable_param("shift", shift);
                b.templates(&pods_for_station);
                b.transition(
                    "Stage",
                    (
                        TakeArc::new(port_in)
                            .reaching([Reach::new("Bay").at_most(1)])
                            .named("pod"),
                        Param::<u64>::named("shift"),
                    ),
                    (work.named("pod").passing_on("pod"),),
                    |pod: Lent<Net>, shift: u64| -> Result<(PassOn<Net>,), NetError> {
                        let bay = pod.place_ref::<u64>("Bay").expect("Bay");
                        pod.net().put(bay, shift)?;
                        Ok((pod.pass_on(),))
                    },
                )
                .inline();
                b.transition(
                    "Finish",
                    (TakeArc::new(work).named("pod"),),
                    (port_out.named("pod").passing_on("pod"),),
                    |pod: Lent<Net>| (pod.pass_on(),),
                )
                .inline();
                b.build()
            },
        );

        let mut all = stations.clone();
        let inner = stations.clone();
        all.register("Hub", move |_: &Params| -> Result<Net, BoxedError> {
            let mut b = NetBuilder::new();
            b.exposed();
            let entry = b.place_nested::<Net>("Entry");
            let cargo = b.place::<u64>("Cargo");
            let done = b.place_nested::<Net>("Done");
            b.serializable(entry);
            b.serializable(cargo);
            b.serializable(done);
            b.templates(&inner);
            let station = b.subnet_place("Station", inner.build("Station", &Params::new())?);
            let st_in = b.port_of::<Net>(station, "In");
            let st_out = b.port_of::<Net>(station, "Out");

            b.transition(
                "LoadAndFeed",
                (
                    TakeArc::new(cargo).named("cargo"),
                    TakeArc::new(entry)
                        .reaching([Reach::new("Bay").passing_on("cargo")])
                        .named("pod"),
                ),
                (st_in.named("pod").passing_on("pod"),),
                |item: Lent<u64>, pod: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                    let bay = pod.place_ref::<u64>("Bay").expect("Bay");
                    pod.net().put_lent(bay, item)?;
                    Ok((pod.pass_on(),))
                },
            )
            .inline();
            b.transition(
                "Collect",
                (TakeArc::new(st_out).named("pod"),),
                (done.named("pod").passing_on("pod"),),
                |pod: Lent<Net>| (pod.pass_on(),),
            )
            .inline();
            Ok(b.build()?)
        });
        all
    }

    fn enable_checks_deep(net: &mut Net) {
        net.check_kept_answers(true);
        net.record_events(true);
        let station = net.place_named("Station").expect("Station");
        net.subnet_scope(station, |sub| {
            sub.check_kept_answers(true);
            sub.record_events(true);
        })
        .expect("station not held");
    }

    fn describe_firing(net: &Net, firing: &Firing) -> String {
        let name_of = |n: &Net, place: PlaceId| {
            n.places()
                .find(|(id, _)| *id == place)
                .expect("place")
                .1
                .name
                .to_owned()
        };
        let mut parts = Vec::new();
        let mut at = net;
        for (step, &id) in firing.path().iter().zip(firing.nested_ids()) {
            parts.push(name_of(at, step.place()));
            at = match step {
                PathStep::Subnet { place } => at.subnet(*place).expect("subnet"),
                PathStep::Token { place, token, .. } => {
                    at.nested(*place, *token)
                        .expect("nested")
                        .into_iter()
                        .find(|(_, inner)| inner.id() == id)
                        .expect("inner net")
                        .1
                }
                other => unreachable!("unexpected path step: {other:?}"),
            };
        }
        parts.push(
            at.transitions()
                .find(|(id, _)| *id == firing.transition())
                .expect("transition")
                .1
                .name
                .to_owned(),
        );
        parts.join(" / ")
    }

    fn assert_port_sync(net: &Net, label: &str) -> Result<(), TestCaseError> {
        let station_id = net.place_named("Station").expect("Station");
        let sub = net.subnet(station_id).expect("subnet");
        for port_name in ["In", "Out"] {
            let win = net
                .port_ref::<Net>(station_id, port_name)
                .expect("window ref")
                .id();
            let port = sub.place_named(port_name).expect("port");
            let win_ids: Vec<_> = net.tokens(win).map(|(id, _)| id).collect();
            let port_ids: Vec<_> = sub.tokens(port).map(|(id, _)| id).collect();
            prop_assert_eq!(
                win_ids,
                port_ids,
                "{}: port {} ids out of sync",
                label,
                port_name
            );
            prop_assert_eq!(
                net.count(win),
                sub.count(port),
                "{}: port {} count out of sync",
                label,
                port_name
            );
            prop_assert_eq!(
                net.holding(win),
                sub.holding(port),
                "{}: port {} holding out of sync",
                label,
                port_name
            );
        }
        exercise_kept_checks(net, &format!("{label}/outer"))?;
        exercise_kept_checks(sub, &format!("{label}/station"))?;
        Ok(())
    }

    fn apply_serde_op(
        net: &mut Net,
        templates: &Templates,
        op: &SerdeOp,
    ) -> Result<Option<String>, TestCaseError> {
        let entry = net.place_ref::<Net>("Entry").expect("Entry");
        let cargo = net.place_ref::<u64>("Cargo").expect("Cargo");
        let station = net.place_named("Station").expect("Station");
        match *op {
            SerdeOp::InjectPod(bonus) => {
                if net.count(entry.id()) < 3 {
                    let mut p = Params::new();
                    p.insert("bonus".into(), bonus.into());
                    let mut pod = templates.build("Pod", &p).expect("Pod");
                    pod.check_kept_answers(true);
                    pod.record_events(true);
                    net.put(entry, pod);
                }
                Ok(None)
            }
            SerdeOp::InjectCargo(val) => {
                if net.count(cargo.id()) < 5 {
                    net.put(cargo, val);
                }
                Ok(None)
            }
            SerdeOp::DeepFire => {
                let fired = net
                    .fire_with(None, Launch::WAIT)
                    .map_err(|e| TestCaseError::fail(format!("DeepFire failed: {e}")))?;
                Ok(fired.map(|f| describe_firing(net, &f)))
            }
            SerdeOp::SetStationShift(shift) => {
                net.subnet_scope(station, |sub| sub.set_param("shift", shift))
                    .expect("station scope")
                    .expect("shift param");
                Ok(None)
            }
            SerdeOp::SetPodBonus(bonus) => {
                let first = net.tokens(entry.id()).next().map(|(tok, _)| tok);
                if let Some(tok) = first {
                    net.nested_scope(entry.id(), tok, |nets| {
                        let _ = nets[0].1.set_param("bonus", bonus);
                    })
                    .expect("pod scope");
                }
                Ok(None)
            }
        }
    }

    proptest! {
        #![proptest_config(config(48))]

        #[test]
        fn nested_serde_round_trip(
            prefix in prop::collection::vec(arb_serde_op(), 4..18),
            suffix in prop::collection::vec(arb_serde_op(), 4..18),
            outer_first in any::<bool>(),
        ) {
            let templates = build_templates();
            let mut original = templates.build("Hub", &Params::new()).expect("Hub builds");
            enable_checks_deep(&mut original);
            let station = original.place_named("Station").expect("Station");
            let rule = if outer_first {
                Stepping::OuterFirst
            } else {
                Stepping::InnerFirst
            };
            original.set_stepping(station, rule).expect("set_stepping");

            // Seed one initial pod and cargo so early fires are active.
            let entry = original.place_ref::<Net>("Entry").expect("Entry");
            let cargo = original.place_ref::<u64>("Cargo").expect("Cargo");
            let mut pod = templates.build("Pod", &Params::new()).expect("Pod");
            pod.check_kept_answers(true);
            original.put(entry, pod);
            original.put(cargo, 7);

            let mut prev = std::collections::BTreeMap::new();
            for (i, op) in prefix.iter().enumerate() {
                apply_serde_op(&mut original, &templates, op)?;
                check_place_limits(&original, &mut prev, &format!("prefix {i}"))?;
                assert_port_sync(&original, &format!("prefix {i}"))?;
            }

            // Save, restore, duplicate, and export/import marking.
            let saved = original.to_json().expect("to_json");
            let mut restored = templates.restore(saved).expect("restore");
            restored.set_stepping(station, rule).expect("restore stepping");
            enable_checks_deep(&mut restored);

            let mut duplicated = original.duplicate().expect("duplicate");
            prop_assert_eq!(duplicated.stepping(station), Some(rule));
            enable_checks_deep(&mut duplicated);

            let marking = original.export_marking().expect("export_marking");
            prop_assert_eq!(&restored.export_marking().expect("restored marking"), &marking);
            prop_assert_eq!(&duplicated.export_marking().expect("dup marking"), &marking);
            prop_assert_eq!(restored.counts(), original.counts());
            prop_assert_eq!(duplicated.counts(), original.counts());
            prop_assert_eq!(
                restored.subnet(station).unwrap().counts(),
                original.subnet(station).unwrap().counts()
            );
            prop_assert_eq!(
                duplicated.subnet(station).unwrap().counts(),
                original.subnet(station).unwrap().counts()
            );

            let mut imported = templates.build("Hub", &Params::new()).expect("fresh Hub");
            imported.import_marking(&marking).expect("import_marking");
            enable_checks_deep(&mut imported);
            prop_assert_eq!(&imported.export_marking().expect("imported marking"), &marking);
            assert_port_sync(&restored, "post-restore")?;
            assert_port_sync(&duplicated, "post-duplicate")?;
            assert_port_sync(&imported, "post-import")?;

            // Lockstep execution across original, restored, and duplicated.
            for (i, op) in suffix.iter().enumerate() {
                let d_orig = apply_serde_op(&mut original, &templates, op)?;
                let d_rest = apply_serde_op(&mut restored, &templates, op)?;
                let d_dup = apply_serde_op(&mut duplicated, &templates, op)?;
                prop_assert_eq!(&d_rest, &d_orig, "suffix {}: restored firing diverged", i);
                prop_assert_eq!(&d_dup, &d_orig, "suffix {}: duplicated firing diverged", i);

                let m_orig = original.export_marking().expect("orig marking");
                prop_assert_eq!(
                    &restored.export_marking().expect("rest marking"),
                    &m_orig,
                    "suffix {}: restored marking diverged",
                    i
                );
                prop_assert_eq!(
                    &duplicated.export_marking().expect("dup marking"),
                    &m_orig,
                    "suffix {}: duplicated marking diverged",
                    i
                );
                assert_port_sync(&original, &format!("suffix {i} orig"))?;
                assert_port_sync(&restored, &format!("suffix {i} rest"))?;
                assert_port_sync(&duplicated, &format!("suffix {i} dup"))?;
            }

            // Drain all three to quiescence in lockstep.
            for drain_step in 0..64 {
                let d_orig = apply_serde_op(&mut original, &templates, &SerdeOp::DeepFire)?;
                let d_rest = apply_serde_op(&mut restored, &templates, &SerdeOp::DeepFire)?;
                let d_dup = apply_serde_op(&mut duplicated, &templates, &SerdeOp::DeepFire)?;
                prop_assert_eq!(&d_rest, &d_orig, "drain {}: restored diverged", drain_step);
                prop_assert_eq!(&d_dup, &d_orig, "drain {}: duplicated diverged", drain_step);
                if d_orig.is_none() {
                    break;
                }
            }
            prop_assert_eq!(
                restored.export_marking().expect("final rest"),
                original.export_marking().expect("final orig")
            );
            prop_assert_eq!(
                duplicated.export_marking().expect("final dup"),
                original.export_marking().expect("final orig")
            );
        }
    }
}

// =============================================================================
// Property registrations
// =============================================================================

proptest! {
    #![proptest_config(config(32))]

    #[test]
    fn subnet_windows_and_deep_lifecycle(
        ops in prop::collection::vec(arb_subnet_op(), 16..34),
    ) {
        run_subnet_case(ops)?;
    }

    #[test]
    fn carried_nets_reaches_and_busy_tokens(
        ops in prop::collection::vec(arb_carried_op(), 16..34),
    ) {
        run_carried_case(ops)?;
    }
}
