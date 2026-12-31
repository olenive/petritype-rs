//! Stage 2 property tests: core firing lifecycle state machines.
//!
//! Randomized action-sequence (`Vec<Op>`) tests covering:
//! 1. Concurrent inline and gated threaded firings, reservations (`waits_for_launch`),
//!    `launch` / `cancel` (by transition and by firing id), `pass_on`, partial/empty/failing
//!    transition function outcomes, `catch_up`, `cancel_in_flight` (with
//!    abandoned functions and pending returns), `try_put` / `remove`,
//!    `set_param`, `switch_on` / `switch_off`, place `capacity` &
//!    `minimum`, concurrent readers & takers, priorities, and `batch`
//!    firings.
//! 2. Retries (`tries > 1`), `wait_between_tries` (zero, parameterized, doubling, and
//!    wait functions), `ManualTime` advances, `set_param` wait reworking & wait failure,
//!    `switched_off_when_failed`, `net_time_deadline`, and interactions with `catch_up`,
//!    `cancel`, and `cancel_in_flight`.
//! 3. `serde` snapshot / JSON save-restore / marking export-import / `duplicate` round-trips
//!    with lockstep post-restore execution (behind `#[cfg(feature = "serde")]`).
//!
//! Every net enables `check_kept_answers(true)` and `record_events(true)`, and every step
//! checks token accounting, place limits, `InFlightSummary`, ended-firing return lists,
//! and event-log lifecycle pairing. Zero wall-clock sleeps are used anywhere.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::num::NonZeroUsize;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use proptest::prelude::*;

use petritype::control::Value;
use petritype::{
    AskFiring, Clock, Counts, Does, Event, FailureKind, Firing, FiringId, Guard, Launch, Lent,
    ManualTime, Net, NetBuilder, NetError, Outcome, Param, Parameter, PassOn, PlaceId, PlaceRef,
    Priority, ReadArc, ResetArc, SurveyArc, TakeArc, Timing, TokenId, TransitionId, Waited,
};

use crate::common::{config, start_time};
use crate::support::gate::{PATIENCE, Returns};

// ----- shared error type for controlled transition function failures ---------

#[derive(Debug, Clone)]
struct PlannedFailure(&'static str);

impl std::fmt::Display for PlannedFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for PlannedFailure {}

// ----- deterministic gated worker hub with RAII cleanup ----------------------

/// What a gated threaded transition function does once released by the test
/// harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FunctionAction {
    Succeed,
    SucceedTwo,
    ReturnEmpty,
    Fail,
    OutputFault,
}

#[derive(Debug, Clone, Copy)]
struct WaitingTicket {
    ticket: u64,
    firing: FiringId,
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

/// Coordinates threaded transition functions deterministically using a
/// `Condvar`, with no wall-clock sleeps. Wrapped by [`GateGuard`] so that
/// every waiting thread is always released and drained even on
/// `prop_assert!` failure or panic.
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

    /// Called by a threaded transition function on entry. Parks until the
    /// test explicitly releases this ticket or shuts down the hub.
    fn park(self: &Arc<Self>, firing: FiringId) -> FunctionAction {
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
        s.waiting.push(WaitingTicket { ticket, firing });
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

    /// Blocks until at least `expected` functions have entered
    /// [`Self::park`].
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

    /// Releases the `slot % len`-th waiting ticket matching `filter`, returning
    /// its `FiringId` if one was waiting.
    fn release_matching(
        &self,
        slot: usize,
        action: FunctionAction,
        mut filter: impl FnMut(FiringId) -> bool,
    ) -> Option<FiringId> {
        let mut s = self.lock();
        let matching: Vec<usize> = s
            .waiting
            .iter()
            .enumerate()
            .filter_map(|(i, w)| filter(w.firing).then_some(i))
            .collect();
        if matching.is_empty() {
            return None;
        }
        let idx = matching[slot % matching.len()];
        let entry = s.waiting.remove(idx);
        s.released.insert(entry.ticket, action);
        self.changed.notify_all();
        Some(entry.firing)
    }

    /// Releases every waiting ticket matching `filter`, returning how many were released.
    fn release_all_matching(
        &self,
        action: FunctionAction,
        mut filter: impl FnMut(FiringId) -> bool,
    ) -> usize {
        let mut s = self.lock();
        let mut released_count = 0;
        let mut kept = Vec::with_capacity(s.waiting.len());
        for entry in std::mem::take(&mut s.waiting) {
            if filter(entry.firing) {
                s.released.insert(entry.ticket, action);
                released_count += 1;
            } else {
                kept.push(entry);
            }
        }
        s.waiting = kept;
        if released_count > 0 {
            self.changed.notify_all();
        }
        released_count
    }

    /// Returns whether `firing` currently has a transition function parked
    /// at the gate.
    fn is_parked(&self, firing: FiringId) -> bool {
        self.lock().waiting.iter().any(|w| w.firing == firing)
    }

    /// Releases every currently waiting ticket and marks shutdown, waiting for
    /// all active transition function closures to exit so no worker thread
    /// is leaked.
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

/// RAII guard that guarantees all gated threads are unblocked and drained
/// when a test case exits (normally or via assertion failure / panic).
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

// ----- reusable lifecycle invariant auditor ----------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FiringPhase {
    Reserved,
    InFlight { try_number: u32 },
    BetweenTries { try_number: u32 },
    EndedLanded,
    EndedFailed(FailureKind),
}

#[derive(Debug, Clone)]
struct FiringRecord {
    transition: TransitionId,
    phase: FiringPhase,
    ever_launched: bool,
}

#[derive(Debug, Clone)]
enum TokenLoc {
    InPlace {
        place: PlaceId,
        readers: BTreeSet<u64>,
    },
    Taken {
        place: PlaceId,
        by: u64,
    },
}

#[derive(Debug, Clone, Copy)]
struct PlaceLimits {
    capacity: Option<u32>,
    minimum: u32,
}

/// Shadow model checking every lifecycle invariant against a live [`Net`]
/// after every step:
/// - event-log firing state machine & unique monotonic `FiringId`s
/// - exact token accounting (`InPlace` free / read, `Taken`, consumed / removed)
/// - place `capacity` and `minimum` limits & `Holding` fields
/// - `InFlightSummary` vs `firings_in_flight`, `firings_reserved`, `firings_between_tries`, `abandoned`
/// - `Counts` (net-wide and per-transition)
/// - `Firing` handle state consistency
/// - ended-firing return-list completeness & uniqueness for `catch_up` / `cancel_in_flight`
struct Audit {
    places: BTreeMap<PlaceId, PlaceLimits>,
    prev_counts: BTreeMap<PlaceId, usize>,
    inline_transitions: BTreeSet<TransitionId>,
    all_transitions: Vec<TransitionId>,
    /// Starting per-transition counts (non-zero when auditing a restored or duplicated net).
    initial_counts: BTreeMap<TransitionId, Counts>,
    max_firing_id: u64,
    firings: BTreeMap<u64, FiringRecord>,
    /// Active firing ids (`u64`) that currently have an abandoned
    /// transition function running (multi-count because retries could
    /// abandon a try function, then later cancel/timeout again).
    abandoned_functions: BTreeMap<u64, usize>,
    /// Tokens currently live (in a place or taken by an active firing).
    live_tokens: BTreeMap<TokenId, TokenLoc>,
    /// Handles handed back by `fire`/`step`/`launch`, checked on every step.
    handles: BTreeMap<u64, Firing>,
    /// Total threaded transition function invocations expected to arrive at
    /// `GateHub`.
    expected_arrivals: usize,
}

impl Audit {
    fn new(net: &Net) -> Self {
        let mut places = BTreeMap::new();
        let mut prev_counts = BTreeMap::new();
        let mut live_tokens = BTreeMap::new();
        for (pid, info) in net.places() {
            places.insert(
                pid,
                PlaceLimits {
                    capacity: info.capacity,
                    minimum: info.minimum,
                },
            );
            prev_counts.insert(pid, net.count(pid));
            for (tid, _) in net.tokens(pid) {
                let prev = live_tokens.insert(
                    tid,
                    TokenLoc::InPlace {
                        place: pid,
                        readers: BTreeSet::new(),
                    },
                );
                assert!(prev.is_none(), "duplicate initial token id {tid:?}");
            }
        }
        let mut inline_transitions = BTreeSet::new();
        let mut all_transitions = Vec::new();
        let mut initial_counts = BTreeMap::new();
        for (tid, info) in net.transitions() {
            all_transitions.push(tid);
            initial_counts.insert(tid, net.transition_counts(tid));
            if info.runs == petritype::Runs::Inline {
                inline_transitions.insert(tid);
            }
        }
        Self {
            places,
            prev_counts,
            inline_transitions,
            all_transitions,
            initial_counts,
            max_firing_id: 0,
            firings: BTreeMap::new(),
            abandoned_functions: BTreeMap::new(),
            live_tokens,
            handles: BTreeMap::new(),
            expected_arrivals: 0,
        }
    }

    fn record_handle(&mut self, firing: Firing) {
        self.handles.entry(firing.id().get()).or_insert(firing);
    }

    fn record_handles(&mut self, firings: &[Firing]) {
        for f in firings {
            self.record_handle(f.clone());
        }
    }

    /// Processes all events emitted since the last check, waits for any newly
    /// launched threaded functions to reach `hub` (if provided), validates
    /// any `ended_returns` from `catch_up` / `cancel_in_flight`, and
    /// asserts all post-step invariants.
    fn check(
        &mut self,
        net: &mut Net,
        hub: Option<&GateHub>,
        ended_returns: Option<&[Firing]>,
        step_label: &str,
    ) -> Result<(), TestCaseError> {
        let events: Vec<Event> = net.drain_events().collect();

        // Track which firings ended during this step, and which threaded
        // functions launched.
        let mut ended_this_step: BTreeSet<u64> = BTreeSet::new();
        let mut threaded_launched_this_step: Vec<u64> = Vec::new();
        let mut failed_this_step: BTreeSet<u64> = BTreeSet::new();

        for event in &events {
            match event {
                Event::Added {
                    place,
                    token,
                    firing: None,
                } => {
                    prop_assert!(
                        !self.live_tokens.contains_key(token),
                        "{}: Event::Added for already-live token {:?}",
                        step_label,
                        token
                    );
                    self.live_tokens.insert(
                        *token,
                        TokenLoc::InPlace {
                            place: *place,
                            readers: BTreeSet::new(),
                        },
                    );
                }
                Event::Removed {
                    place,
                    token,
                    firing: None,
                } => match self.live_tokens.remove(token) {
                    Some(TokenLoc::InPlace {
                        place: actual,
                        readers,
                    }) => {
                        prop_assert_eq!(actual, *place, "{}: Removed place mismatch", step_label);
                        prop_assert!(
                            readers.is_empty(),
                            "{}: token {:?} removed while being read by {:?}",
                            step_label,
                            token,
                            readers
                        );
                    }
                    other => {
                        return Err(TestCaseError::fail(format!(
                            "{step_label}: Event::Removed for non-InPlace token {token:?}: {other:?}"
                        )));
                    }
                },
                Event::Reserved {
                    firing,
                    transition,
                    tokens,
                    ..
                } => {
                    let fid = firing.get();
                    prop_assert!(
                        fid > self.max_firing_id,
                        "{}: non-monotonic firing id {} <= {}",
                        step_label,
                        fid,
                        self.max_firing_id
                    );
                    prop_assert!(
                        !self.firings.contains_key(&fid),
                        "{}: duplicate firing id {}",
                        step_label,
                        fid
                    );
                    self.max_firing_id = fid;
                    self.firings.insert(
                        fid,
                        FiringRecord {
                            transition: *transition,
                            phase: FiringPhase::Reserved,
                            ever_launched: false,
                        },
                    );
                    self.apply_input_tokens(fid, tokens, step_label)?;
                }
                Event::Launched {
                    firing,
                    transition,
                    tokens,
                    ..
                } => {
                    let fid = firing.get();
                    if let Some(toks) = tokens {
                        prop_assert!(
                            fid > self.max_firing_id,
                            "{}: non-monotonic firing id {} <= {}",
                            step_label,
                            fid,
                            self.max_firing_id
                        );
                        prop_assert!(
                            !self.firings.contains_key(&fid),
                            "{}: duplicate firing id {}",
                            step_label,
                            fid
                        );
                        self.max_firing_id = fid;
                        self.firings.insert(
                            fid,
                            FiringRecord {
                                transition: *transition,
                                phase: FiringPhase::InFlight { try_number: 1 },
                                ever_launched: true,
                            },
                        );
                        self.apply_input_tokens(fid, toks, step_label)?;
                    } else {
                        let rec = self.firings.get_mut(&fid).ok_or_else(|| {
                            TestCaseError::fail(format!(
                                "{step_label}: Launched(tokens: None) for unknown firing {firing:?}"
                            ))
                        })?;
                        prop_assert_eq!(
                            rec.phase,
                            FiringPhase::Reserved,
                            "{}: Launched(tokens: None) for non-reserved firing {:?}",
                            step_label,
                            firing
                        );
                        prop_assert_eq!(rec.transition, *transition);
                        rec.phase = FiringPhase::InFlight { try_number: 1 };
                        rec.ever_launched = true;
                    }
                    if !self.inline_transitions.contains(transition) {
                        threaded_launched_this_step.push(fid);
                    }
                }
                Event::TryFailed {
                    firing,
                    transition,
                    try_number,
                    abandoned,
                    ..
                } => {
                    let fid = firing.get();
                    let rec = self.firings.get_mut(&fid).ok_or_else(|| {
                        TestCaseError::fail(format!(
                            "{step_label}: TryFailed for unknown firing {firing:?}"
                        ))
                    })?;
                    prop_assert_eq!(rec.transition, *transition);
                    prop_assert_eq!(
                        rec.phase,
                        FiringPhase::InFlight {
                            try_number: *try_number
                        },
                        "{}: TryFailed try_number mismatch for {:?}",
                        step_label,
                        firing
                    );
                    rec.phase = FiringPhase::BetweenTries {
                        try_number: *try_number,
                    };
                    if *abandoned {
                        *self.abandoned_functions.entry(fid).or_insert(0) += 1;
                    }
                }
                Event::TryLaunched {
                    firing,
                    transition,
                    try_number,
                    ..
                } => {
                    let fid = firing.get();
                    let rec = self.firings.get_mut(&fid).ok_or_else(|| {
                        TestCaseError::fail(format!(
                            "{step_label}: TryLaunched for unknown firing {firing:?}"
                        ))
                    })?;
                    prop_assert_eq!(rec.transition, *transition);
                    match rec.phase {
                        FiringPhase::BetweenTries { try_number: prev } => {
                            prop_assert_eq!(
                                *try_number,
                                prev + 1,
                                "{}: TryLaunched non-sequential try number for {:?}",
                                step_label,
                                firing
                            );
                        }
                        other => {
                            return Err(TestCaseError::fail(format!(
                                "{step_label}: TryLaunched for firing {firing:?} in phase {other:?}"
                            )));
                        }
                    }
                    rec.phase = FiringPhase::InFlight {
                        try_number: *try_number,
                    };
                    if !self.inline_transitions.contains(transition) {
                        threaded_launched_this_step.push(fid);
                    }
                }
                Event::Landed {
                    firing,
                    transition,
                    produced,
                    ..
                } => {
                    let fid = firing.get();
                    let rec = self.firings.get_mut(&fid).ok_or_else(|| {
                        TestCaseError::fail(format!(
                            "{step_label}: Landed for unknown firing {firing:?}"
                        ))
                    })?;
                    prop_assert_eq!(rec.transition, *transition);
                    prop_assert!(
                        matches!(rec.phase, FiringPhase::InFlight { .. }),
                        "{}: Landed for firing {:?} not InFlight: {:?}",
                        step_label,
                        firing,
                        rec.phase
                    );
                    rec.phase = FiringPhase::EndedLanded;
                    prop_assert!(
                        ended_this_step.insert(fid),
                        "{}: firing {:?} ended twice in one step",
                        step_label,
                        firing
                    );

                    // Release read shares held by this firing.
                    self.release_reads(fid);

                    // Collect tokens taken by this firing.
                    let taken_by_this: BTreeSet<TokenId> = self
                        .live_tokens
                        .iter()
                        .filter_map(|(tid, loc)| match loc {
                            TokenLoc::Taken { by, .. } if *by == fid => Some(*tid),
                            _ => None,
                        })
                        .collect();

                    let mut passed_on = BTreeSet::new();
                    for placed in produced {
                        if taken_by_this.contains(&placed.id) {
                            prop_assert!(
                                passed_on.insert(placed.id),
                                "{}: token {:?} passed on twice by {:?}",
                                step_label,
                                placed.id,
                                firing
                            );
                            self.live_tokens.insert(
                                placed.id,
                                TokenLoc::InPlace {
                                    place: placed.place,
                                    readers: BTreeSet::new(),
                                },
                            );
                        } else {
                            prop_assert!(
                                !self.live_tokens.contains_key(&placed.id),
                                "{}: Landed produced already-live token {:?}",
                                step_label,
                                placed.id
                            );
                            self.live_tokens.insert(
                                placed.id,
                                TokenLoc::InPlace {
                                    place: placed.place,
                                    readers: BTreeSet::new(),
                                },
                            );
                        }
                    }

                    // Any taken token not passed on was consumed.
                    for tid in taken_by_this {
                        if !passed_on.contains(&tid) {
                            self.live_tokens.remove(&tid);
                        }
                    }
                }
                Event::Failed {
                    firing,
                    transition,
                    kind,
                    put_back,
                    abandoned,
                    ..
                } => {
                    let fid = firing.get();
                    let rec = self.firings.get_mut(&fid).ok_or_else(|| {
                        TestCaseError::fail(format!(
                            "{step_label}: Failed for unknown firing {firing:?}"
                        ))
                    })?;
                    prop_assert_eq!(rec.transition, *transition);
                    match rec.phase {
                        FiringPhase::Reserved => prop_assert!(
                            !*abandoned,
                            "{}: reserved firing {:?} failed with abandoned=true",
                            step_label,
                            firing
                        ),
                        // Its last try has failed already, and said whether its function was
                        // abandoned: that one runs on or has returned.
                        FiringPhase::BetweenTries { .. } => prop_assert_eq!(
                            *abandoned,
                            self.abandoned_functions.contains_key(&fid),
                            "{}: firing {:?} failed between tries",
                            step_label,
                            firing
                        ),
                        FiringPhase::InFlight { .. } if *abandoned => {
                            *self.abandoned_functions.entry(fid).or_insert(0) += 1;
                        }
                        FiringPhase::InFlight { .. } => {}
                        other => {
                            return Err(TestCaseError::fail(format!(
                                "{step_label}: double-ending Failed for firing {firing:?} in phase {other:?}"
                            )));
                        }
                    }
                    rec.phase = FiringPhase::EndedFailed(*kind);
                    prop_assert!(
                        ended_this_step.insert(fid),
                        "{}: firing {:?} ended twice in one step",
                        step_label,
                        firing
                    );
                    failed_this_step.insert(fid);

                    // Release read shares held by this firing.
                    self.release_reads(fid);

                    // Verify put_back matches exact set of tokens taken by this firing.
                    let expected_taken: BTreeMap<TokenId, PlaceId> = self
                        .live_tokens
                        .iter()
                        .filter_map(|(tid, loc)| match loc {
                            TokenLoc::Taken { place, by } if *by == fid => Some((*tid, *place)),
                            _ => None,
                        })
                        .collect();
                    let mut actual_put_back: BTreeMap<TokenId, PlaceId> = BTreeMap::new();
                    for placed in put_back {
                        prop_assert!(
                            actual_put_back.insert(placed.id, placed.place).is_none(),
                            "{}: duplicate put_back token {:?}",
                            step_label,
                            placed.id
                        );
                    }
                    prop_assert_eq!(
                        actual_put_back,
                        expected_taken,
                        "{}: put_back mismatch for failed firing {:?}",
                        step_label,
                        firing
                    );
                    for placed in put_back {
                        self.live_tokens.insert(
                            placed.id,
                            TokenLoc::InPlace {
                                place: placed.place,
                                readers: BTreeSet::new(),
                            },
                        );
                    }
                }
                Event::FunctionReturned { firing, .. } => {
                    let fid = firing.get();
                    let count = self.abandoned_functions.get_mut(&fid).ok_or_else(|| {
                        TestCaseError::fail(format!(
                            "{step_label}: FunctionReturned for non-abandoned firing {firing:?}"
                        ))
                    })?;
                    *count -= 1;
                    if *count == 0 {
                        self.abandoned_functions.remove(&fid);
                    }
                }
                Event::Switched { .. }
                | Event::ParamChanged { .. }
                | Event::Mutated { .. }
                | Event::Resynced => {}
                other => {
                    return Err(TestCaseError::fail(format!(
                        "{step_label}: unexpected event in flat lifecycle net: {other:?}"
                    )));
                }
            }
        }

        // Wait for any newly spawned threaded functions (that did not fail
        // before spawning) to arrive at the gate so thread state is
        // deterministic before the next step.
        if let Some(hub) = hub {
            let mut newly_spawned = 0usize;
            for fid in threaded_launched_this_step {
                if !failed_this_step.contains(&fid) {
                    newly_spawned += 1;
                }
            }
            if newly_spawned > 0 {
                self.expected_arrivals += newly_spawned;
                hub.wait_arrived(self.expected_arrivals);
            }
        }

        // Check ended-firing return list completeness & uniqueness when provided.
        if let Some(returned) = ended_returns {
            let mut returned_ids = BTreeSet::new();
            for f in returned {
                prop_assert!(
                    returned_ids.insert(f.id().get()),
                    "{}: duplicate firing {:?} in ended return list",
                    step_label,
                    f.id()
                );
                prop_assert!(
                    f.outcome().is_some(),
                    "{}: non-ended firing {:?} in ended return list",
                    step_label,
                    f.id()
                );
                prop_assert!(!f.is_reserved() && !f.is_between_tries());
            }
            prop_assert_eq!(
                returned_ids,
                ended_this_step,
                "{}: ended return list != Landed/Failed events of this step",
                step_label
            );
        }

        // 1. Trigger kept-answer checks on read queries.
        let _ = net.enabled();
        let _ = net.firable();
        let _ = net.transition_statuses();
        let _ = net.next_due();
        let _ = net.threads_in_use();
        for &tid in &self.all_transitions {
            let _ = net.transition_status(tid);
            let _ = net.why_held_back(tid);
            let _ = net.is_waiting_for_thread(tid);
        }

        // 2. Active firing lists & Summary invariants.
        let in_flight = net.firings_in_flight();
        let reserved = net.firings_reserved();
        let between = net.firings_between_tries();
        let abandoned = net.abandoned();
        let summary = net.in_flight_summary();

        let expected_in_flight: BTreeSet<u64> = self
            .firings
            .iter()
            .filter_map(|(id, r)| matches!(r.phase, FiringPhase::InFlight { .. }).then_some(*id))
            .collect();
        let expected_reserved: BTreeSet<u64> = self
            .firings
            .iter()
            .filter_map(|(id, r)| matches!(r.phase, FiringPhase::Reserved).then_some(*id))
            .collect();
        let expected_between: BTreeSet<u64> = self
            .firings
            .iter()
            .filter_map(|(id, r)| {
                matches!(r.phase, FiringPhase::BetweenTries { .. }).then_some(*id)
            })
            .collect();

        let actual_in_flight: BTreeSet<u64> = in_flight.iter().map(|f| f.firing.get()).collect();
        let actual_reserved: BTreeSet<u64> = reserved.iter().map(|f| f.firing.get()).collect();
        let actual_between: BTreeSet<u64> = between.iter().map(|f| f.firing.get()).collect();

        prop_assert_eq!(
            actual_in_flight.len(),
            in_flight.len(),
            "{}: duplicate in firings_in_flight",
            step_label
        );
        prop_assert_eq!(
            actual_reserved.len(),
            reserved.len(),
            "{}: duplicate in firings_reserved",
            step_label
        );
        prop_assert_eq!(
            actual_between.len(),
            between.len(),
            "{}: duplicate in firings_between_tries",
            step_label
        );

        prop_assert_eq!(
            &actual_in_flight,
            &expected_in_flight,
            "{}: firings_in_flight mismatch",
            step_label
        );
        prop_assert_eq!(
            &actual_reserved,
            &expected_reserved,
            "{}: firings_reserved mismatch",
            step_label
        );
        prop_assert_eq!(
            &actual_between,
            &expected_between,
            "{}: firings_between_tries mismatch",
            step_label
        );

        // Pairwise disjointness across the three active states.
        prop_assert!(actual_in_flight.is_disjoint(&actual_reserved));
        prop_assert!(actual_in_flight.is_disjoint(&actual_between));
        prop_assert!(actual_reserved.is_disjoint(&actual_between));

        // Summary counts match actual lists.
        prop_assert_eq!(
            summary.in_flight,
            in_flight.len(),
            "{}: summary.in_flight",
            step_label
        );
        prop_assert_eq!(
            summary.reserved,
            reserved.len(),
            "{}: summary.reserved",
            step_label
        );
        prop_assert_eq!(
            summary.between_tries,
            between.len(),
            "{}: summary.between_tries",
            step_label
        );
        prop_assert_eq!(
            summary.abandoned,
            abandoned.len(),
            "{}: summary.abandoned",
            step_label
        );

        let expected_abandoned_total: usize = self.abandoned_functions.values().sum();
        prop_assert_eq!(
            abandoned.len(),
            expected_abandoned_total,
            "{}: abandoned count mismatch",
            step_label
        );

        // Summary.longest matches earliest launched in_flight firing.
        let expected_longest = in_flight
            .iter()
            .min_by_key(|f| (f.launched_at, f.firing.get()))
            .map(|f| (f.firing, f.transition, f.launched_at));
        let actual_longest = summary
            .longest
            .as_ref()
            .map(|l| (l.firing, l.transition, l.launched_at));
        prop_assert_eq!(
            actual_longest,
            expected_longest,
            "{}: summary.longest",
            step_label
        );

        // `net.in_flight()` and `net.is_in_flight(t)` match `firings_in_flight()`.
        let actual_in_flight_t: BTreeSet<TransitionId> = net.in_flight().into_iter().collect();
        let expected_in_flight_t: BTreeSet<TransitionId> =
            in_flight.iter().map(|f| f.transition).collect();
        prop_assert_eq!(
            &actual_in_flight_t,
            &expected_in_flight_t,
            "{}: net.in_flight() mismatch",
            step_label
        );
        for &t in &self.all_transitions {
            prop_assert_eq!(
                net.is_in_flight(t),
                expected_in_flight_t.contains(&t),
                "{}: is_in_flight({:?}) mismatch",
                step_label,
                t
            );
        }

        // 3. Counts consistency (net-wide and per-transition).
        let mut expected_total = Counts::default();
        for &t in &self.all_transitions {
            let mut tc = self.initial_counts.get(&t).copied().unwrap_or_default();
            for rec in self.firings.values().filter(|r| r.transition == t) {
                tc.reserved += 1;
                if rec.ever_launched {
                    tc.launched += 1;
                }
                match rec.phase {
                    FiringPhase::EndedLanded => tc.landed += 1,
                    FiringPhase::EndedFailed(_) => tc.failed += 1,
                    _ => {}
                }
            }
            prop_assert_eq!(
                net.transition_counts(t),
                tc,
                "{}: transition_counts({:?}) mismatch",
                step_label,
                t
            );
            expected_total.reserved += tc.reserved;
            expected_total.launched += tc.launched;
            expected_total.landed += tc.landed;
            expected_total.failed += tc.failed;
        }
        prop_assert_eq!(
            net.counts(),
            expected_total,
            "{}: net.counts() mismatch",
            step_label
        );

        // 4. Token accounting cross-check against Net places & taken_token & token_held_by.
        let mut seen_in_places = BTreeSet::new();
        for (&pid, &limits) in &self.places {
            let actual_ids: Vec<TokenId> = net.tokens(pid).map(|(id, _)| id).collect();
            prop_assert_eq!(
                actual_ids.len(),
                net.count(pid),
                "{}: net.count({:?}) != tokens().count()",
                step_label,
                pid
            );
            let actual_set: BTreeSet<TokenId> = actual_ids.iter().copied().collect();
            prop_assert_eq!(
                actual_set.len(),
                actual_ids.len(),
                "{}: duplicate token id in place {:?}",
                step_label,
                pid
            );
            let expected_set: BTreeSet<TokenId> = self
                .live_tokens
                .iter()
                .filter_map(|(tid, loc)| match loc {
                    TokenLoc::InPlace { place, .. } if *place == pid => Some(*tid),
                    _ => None,
                })
                .collect();
            prop_assert_eq!(
                actual_set,
                expected_set,
                "{}: place {:?} token set mismatch",
                step_label,
                pid
            );
            for tid in actual_ids {
                prop_assert!(
                    seen_in_places.insert(tid),
                    "{}: token {:?} present in multiple places",
                    step_label,
                    tid
                );
            }

            // Minimum invariant: no operation in our state machine may lower a place's
            // present count below its declared minimum.
            let before = self.prev_counts[&pid];
            let after = net.count(pid);
            if after < before {
                prop_assert!(
                    after >= limits.minimum as usize,
                    "{}: place {:?} dropped from {} to {} below minimum {}",
                    step_label,
                    pid,
                    before,
                    after,
                    limits.minimum
                );
            }
            self.prev_counts.insert(pid, after);
        }

        // Build lookup of taken tokens reported by active firing lists.
        let mut reported_taken: BTreeMap<TokenId, (PlaceId, u64)> = BTreeMap::new();
        for (fid, tokens) in in_flight
            .iter()
            .map(|f| (f.firing.get(), &f.tokens))
            .chain(reserved.iter().map(|f| (f.firing.get(), &f.tokens)))
            .chain(between.iter().map(|f| (f.firing.get(), &f.tokens)))
        {
            for tok in tokens {
                if tok.does == Does::Take {
                    let prev = reported_taken.insert(tok.id, (tok.place, fid));
                    prop_assert!(
                        prev.is_none(),
                        "{}: token {:?} reported taken by multiple active firings",
                        step_label,
                        tok.id
                    );
                }
            }
        }

        // Cross-check taken tokens and read holders.
        for (&tid, loc) in &self.live_tokens {
            match loc {
                TokenLoc::Taken { place, by } => {
                    prop_assert!(
                        !seen_in_places.contains(&tid),
                        "{}: taken token {:?} also in a place",
                        step_label,
                        tid
                    );
                    prop_assert!(
                        net.taken_token(*place, tid).is_some(),
                        "{}: taken_token({:?}, {:?}) is None",
                        step_label,
                        place,
                        tid
                    );
                    prop_assert_eq!(
                        reported_taken.get(&tid).copied(),
                        Some((*place, *by)),
                        "{}: active firing list missing taken token {:?} for firing {}",
                        step_label,
                        tid,
                        by
                    );
                }
                TokenLoc::InPlace { place, readers } => {
                    let holders: BTreeSet<u64> = net
                        .token_held_by(*place, tid)
                        .into_iter()
                        .map(|h| h.firing.get())
                        .collect();
                    for r in readers {
                        prop_assert!(
                            holders.contains(r),
                            "{}: token_held_by({:?}, {:?}) missing reader {}",
                            step_label,
                            place,
                            tid,
                            r
                        );
                    }
                    // Any extra holder beyond active readers must be an abandoned firing.
                    for h in holders {
                        if !readers.contains(&h) {
                            prop_assert!(
                                self.abandoned_functions.contains_key(&h),
                                "{}: unexpected non-abandoned holder {} on InPlace token {:?}",
                                step_label,
                                h,
                                tid
                            );
                        }
                    }
                }
            }
        }

        // 5. Place limits & Holding invariants.
        let mut expected_coming: BTreeMap<PlaceId, u32> = BTreeMap::new();
        for rr in in_flight
            .iter()
            .flat_map(|f| &f.room_reserved)
            .chain(reserved.iter().flat_map(|f| &f.room_reserved))
            .chain(between.iter().flat_map(|f| &f.room_reserved))
        {
            *expected_coming.entry(rr.place).or_insert(0) += rr.room;
        }
        for (&pid, &limits) in &self.places {
            let h = net.holding(pid);
            let expected_out = self
                .live_tokens
                .values()
                .filter(|loc| matches!(loc, TokenLoc::Taken { place, .. } if *place == pid))
                .count() as u32;
            let coming = expected_coming.get(&pid).copied().unwrap_or(0);
            prop_assert_eq!(
                h.present,
                net.count(pid) as u32,
                "{}: holding.present",
                step_label
            );
            prop_assert_eq!(
                h.out,
                expected_out,
                "{}: holding.out for {:?}",
                step_label,
                pid
            );
            prop_assert_eq!(
                h.coming,
                coming,
                "{}: holding.coming for {:?}",
                step_label,
                pid
            );
            prop_assert_eq!(
                h.held,
                h.present + h.out + h.coming,
                "{}: holding.held != present + out + coming for {:?}",
                step_label,
                pid
            );
            if let Some(cap) = limits.capacity {
                prop_assert!(
                    h.held <= cap,
                    "{}: place {:?} held {} > capacity {}",
                    step_label,
                    pid,
                    h.held,
                    cap
                );
                prop_assert_eq!(
                    h.room,
                    Some(cap - h.held),
                    "{}: holding.room mismatch for {:?}",
                    step_label,
                    pid
                );
            } else {
                prop_assert_eq!(
                    h.coming,
                    0,
                    "{}: unbounded place has coming > 0",
                    step_label
                );
                prop_assert_eq!(
                    h.room,
                    None,
                    "{}: unbounded place has Some(room)",
                    step_label
                );
            }
        }

        // 6. Tracked `Firing` handle state consistency.
        for (&fid, handle) in &self.handles {
            let rec = &self.firings[&fid];
            match rec.phase {
                FiringPhase::Reserved => {
                    prop_assert!(
                        handle.is_reserved(),
                        "{}: handle {} should be reserved",
                        step_label,
                        fid
                    );
                    prop_assert!(!handle.is_between_tries());
                    prop_assert!(handle.outcome().is_none());
                }
                FiringPhase::InFlight { .. } => {
                    prop_assert!(!handle.is_reserved());
                    prop_assert!(!handle.is_between_tries());
                    prop_assert!(handle.outcome().is_none());
                }
                FiringPhase::BetweenTries { .. } => {
                    prop_assert!(!handle.is_reserved());
                    prop_assert!(
                        handle.is_between_tries(),
                        "{}: handle {} should be between_tries",
                        step_label,
                        fid
                    );
                    prop_assert!(handle.outcome().is_none());
                }
                FiringPhase::EndedLanded => {
                    prop_assert!(!handle.is_reserved());
                    prop_assert!(!handle.is_between_tries());
                    prop_assert!(
                        handle.outcome().is_some_and(Outcome::landed),
                        "{}: handle {} should be Landed",
                        step_label,
                        fid
                    );
                }
                FiringPhase::EndedFailed(kind) => {
                    prop_assert!(!handle.is_reserved());
                    prop_assert!(!handle.is_between_tries());
                    prop_assert_eq!(
                        handle.outcome().and_then(Outcome::failure).map(|f| f.kind),
                        Some(kind),
                        "{}: handle {} failure kind mismatch",
                        step_label,
                        fid
                    );
                }
            }
        }

        Ok(())
    }

    fn apply_input_tokens(
        &mut self,
        firing: u64,
        tokens: &[petritype::InputToken],
        step_label: &str,
    ) -> Result<(), TestCaseError> {
        for tok in tokens {
            match tok.does {
                Does::Take => match self.live_tokens.get(&tok.id) {
                    Some(TokenLoc::InPlace { place, readers }) => {
                        prop_assert_eq!(
                            *place,
                            tok.place,
                            "{}: Take token {:?} wrong place",
                            step_label,
                            tok.id
                        );
                        prop_assert!(
                            readers.is_empty(),
                            "{}: firing {} took token {:?} while read by {:?}",
                            step_label,
                            firing,
                            tok.id,
                            readers
                        );
                        self.live_tokens.insert(
                            tok.id,
                            TokenLoc::Taken {
                                place: tok.place,
                                by: firing,
                            },
                        );
                    }
                    other => {
                        return Err(TestCaseError::fail(format!(
                            "{step_label}: firing {firing} took non-InPlace token {:?}: {other:?}",
                            tok.id
                        )));
                    }
                },
                Does::Read => match self.live_tokens.get_mut(&tok.id) {
                    Some(TokenLoc::InPlace { place, readers }) => {
                        prop_assert_eq!(
                            *place,
                            tok.place,
                            "{}: Read token {:?} wrong place",
                            step_label,
                            tok.id
                        );
                        readers.insert(firing);
                    }
                    other => {
                        return Err(TestCaseError::fail(format!(
                            "{step_label}: firing {firing} read non-InPlace token {:?}: {other:?}",
                            tok.id
                        )));
                    }
                },
                _ => {}
            }
        }
        Ok(())
    }

    fn release_reads(&mut self, firing: u64) {
        for loc in self.live_tokens.values_mut() {
            if let TokenLoc::InPlace { readers, .. } = loc {
                readers.remove(&firing);
            }
        }
    }
}

/// Checks `net.snapshot()` agrees with the live `net` on marking, counts, switches,
/// in-flight transitions, and state counter.
fn check_snapshot_matches(net: &Net, step_label: &str) -> Result<(), TestCaseError> {
    let snap = net
        .snapshot()
        .map_err(|e| TestCaseError::fail(format!("{step_label}: snapshot failed: {e}")))?;
    prop_assert_eq!(snap.state_counter(), net.state_counter());
    prop_assert_eq!(snap.counts(), net.counts());
    prop_assert_eq!(snap.in_flight(), net.in_flight());
    for (pid, _) in net.places() {
        prop_assert_eq!(snap.count(pid), net.count(pid));
        let net_ids: Vec<TokenId> = net.tokens(pid).map(|(id, _)| id).collect();
        let snap_ids: Vec<TokenId> = snap.tokens(pid).map(|(id, _)| id).collect();
        prop_assert_eq!(snap_ids, net_ids);
    }
    for (tid, _) in net.transitions() {
        prop_assert_eq!(snap.is_switched_on(tid), net.is_switched_on(tid));
        prop_assert_eq!(snap.transition_counts(tid), net.transition_counts(tid));
    }
    Ok(())
}

// =============================================================================
// Suite 1: Concurrent & gated firing lifecycle
// =============================================================================

#[derive(Debug, Clone, Copy)]
enum InlineChoice {
    PassOn,
    ReturnEmpty,
    Fail,
}

#[derive(Debug, Clone, Copy)]
enum CoreOp {
    QueueInline(InlineChoice),
    FireNamed {
        trans: usize,
        threads: usize,
    },
    FireUnnamed {
        threads: usize,
    },
    Step {
        threads: usize,
    },
    LaunchReservedByTransition {
        val_kind: u8,
        threads: usize,
    },
    LaunchReservedById {
        slot: usize,
        val_kind: u8,
        threads: usize,
    },
    CancelReservedByTransition,
    CancelReservedById {
        slot: usize,
    },
    ReleaseActiveGate {
        slot: usize,
        action: FunctionAction,
        catch_up_after: bool,
    },
    ReleaseAbandoned {
        catch_up_after: bool,
    },
    CatchUp,
    CancelInFlight,
    WaitSafe {
        slot: usize,
    },
    TryPut {
        place: usize,
        val: u32,
    },
    Remove {
        place: usize,
        slot: usize,
    },
    SetParamAllow(bool),
    SetParamBoost(u32),
    SetParamPrio(u8),
    SwitchToggle {
        trans: usize,
        on: bool,
    },
    CheckSnapshot,
}

fn arb_function_action() -> impl Strategy<Value = FunctionAction> {
    prop_oneof![
        3 => Just(FunctionAction::Succeed),
        2 => Just(FunctionAction::SucceedTwo),
        2 => Just(FunctionAction::ReturnEmpty),
        2 => Just(FunctionAction::Fail),
        1 => Just(FunctionAction::OutputFault),
    ]
}

fn arb_inline_choice() -> impl Strategy<Value = InlineChoice> {
    prop_oneof![
        3 => Just(InlineChoice::PassOn),
        2 => Just(InlineChoice::ReturnEmpty),
        2 => Just(InlineChoice::Fail),
    ]
}

fn arb_core_op() -> impl Strategy<Value = CoreOp> {
    prop_oneof![
        2 => arb_inline_choice().prop_map(CoreOp::QueueInline),
        5 => (0usize..7, prop_oneof![Just(1usize), Just(2), Just(4)])
            .prop_map(|(trans, threads)| CoreOp::FireNamed { trans, threads }),
        4 => prop_oneof![Just(1usize), Just(2), Just(4)]
            .prop_map(|threads| CoreOp::FireUnnamed { threads }),
        4 => prop_oneof![Just(1usize), Just(2), Just(4)]
            .prop_map(|threads| CoreOp::Step { threads }),
        3 => (0u8..4, prop_oneof![Just(1usize), Just(2), Just(4)])
            .prop_map(|(val_kind, threads)| CoreOp::LaunchReservedByTransition { val_kind, threads }),
        3 => (0usize..4, 0u8..4, prop_oneof![Just(1usize), Just(2), Just(4)])
            .prop_map(|(slot, val_kind, threads)| CoreOp::LaunchReservedById { slot, val_kind, threads }),
        2 => Just(CoreOp::CancelReservedByTransition),
        2 => (0usize..4).prop_map(|slot| CoreOp::CancelReservedById { slot }),
        6 => (0usize..4, arb_function_action(), any::<bool>())
            .prop_map(|(slot, action, catch_up_after)| CoreOp::ReleaseActiveGate {
                slot,
                action,
                catch_up_after,
            }),
        3 => any::<bool>().prop_map(|catch_up_after| CoreOp::ReleaseAbandoned { catch_up_after }),
        4 => Just(CoreOp::CatchUp),
        2 => Just(CoreOp::CancelInFlight),
        2 => (0usize..6).prop_map(|slot| CoreOp::WaitSafe { slot }),
        4 => (0usize..4, 1u32..20).prop_map(|(place, val)| CoreOp::TryPut { place, val }),
        3 => (0usize..4, 0usize..6).prop_map(|(place, slot)| CoreOp::Remove { place, slot }),
        2 => any::<bool>().prop_map(CoreOp::SetParamAllow),
        2 => (0u32..5).prop_map(CoreOp::SetParamBoost),
        2 => (0u8..3).prop_map(CoreOp::SetParamPrio),
        3 => (0usize..7, any::<bool>()).prop_map(|(trans, on)| CoreOp::SwitchToggle { trans, on }),
        1 => Just(CoreOp::CheckSnapshot),
    ]
}

fn launch_value(kind: u8) -> Value {
    match kind % 4 {
        0 => Value::None,
        1 => Value::Bool(true),
        2 => Value::Number(7.0),
        _ => Value::Text("go".into()),
    }
}

fn launch_with_threads(threads: usize) -> Launch {
    Launch {
        threads: NonZeroUsize::new(threads.max(1)),
        wait: false,
    }
}

struct CoreFixture {
    net: Net,
    places: [PlaceRef<u32>; 4],
    transitions: [TransitionId; 7],
    reserved_t: TransitionId,
    hub: Arc<GateHub>,
    inline_queue: Arc<Mutex<VecDeque<InlineChoice>>>,
}

fn build_core_fixture(
    inbox_seed: &[u32],
    shared_seed: &[u32],
    staging_seed: &[u32],
) -> CoreFixture {
    let hub = GateHub::new();
    let inline_queue: Arc<Mutex<VecDeque<InlineChoice>>> = Arc::default();

    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start_time()));
    b.exposed();

    let inbox = b.place::<u32>("Inbox");
    let shared = b.place::<u32>("Shared");
    let staging = b.place::<u32>("Staging");
    let out = b.place::<u32>("Out");

    b.capacity(inbox, 6);
    b.minimum(inbox, 1);
    b.capacity(shared, 5);
    b.capacity(staging, 6);

    for p in [inbox, shared, staging, out] {
        b.key(p, "even", |n: &u32| n.is_multiple_of(2));
    }

    b.seed(inbox, inbox_seed.iter().copied());
    b.seed(shared, shared_seed.iter().copied());
    b.seed(staging, staging_seed.iter().copied());

    b.param("allow", true);
    b.param("boost", 1_u32);
    b.param("prio_boost", 1.5_f64);

    // T0: Inline pass-on / empty / fail from Inbox -> Staging, reading Shared.
    let iq = Arc::clone(&inline_queue);
    let t_inline_pass = b
        .transition(
            "InlinePass",
            (
                TakeArc::new(inbox).named("in_tok"),
                ReadArc::new(shared).named("shared"),
            ),
            (staging.named("stage").passing_on("in_tok").at_least(0),),
            move |tok: Lent<u32>,
                  _shared: &u32|
                  -> Result<(Option<PassOn<u32>>,), PlannedFailure> {
                let choice = iq
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .pop_front()
                    .unwrap_or(InlineChoice::PassOn);
                match choice {
                    InlineChoice::PassOn => Ok((Some(tok.pass_on()),)),
                    InlineChoice::ReturnEmpty => Ok((None,)),
                    InlineChoice::Fail => Err(PlannedFailure("inline planned failure")),
                }
            },
        )
        .inline()
        .priority(1.0)
        .id();

    // T1: Threaded gated transition function with 0..=2 outputs into capped
    // Staging, reading Shared, dynamic priority driven by `prio_boost`.
    let h1 = Arc::clone(&hub);
    let t_threaded_gate = b
        .transition(
            "ThreadedGate",
            (
                TakeArc::new(inbox).named("in_tok"),
                ReadArc::new(shared).named("shared"),
                AskFiring,
            ),
            (staging.named("stage").at_least(0).at_most(2),),
            move |tok: Lent<u32>,
                  shared: &u32,
                  info: petritype::FiringInfo|
                  -> Result<(Vec<u32>,), PlannedFailure> {
                match h1.park(info.id()) {
                    FunctionAction::Succeed => Ok((vec![*tok + *shared],)),
                    FunctionAction::SucceedTwo => Ok((vec![*tok, *tok + 1],)),
                    FunctionAction::ReturnEmpty => Ok((Vec::new(),)),
                    FunctionAction::Fail => Err(PlannedFailure("threaded gate fail")),
                    FunctionAction::OutputFault => Ok((vec![*tok, *tok + 1, *tok + 2],)),
                }
            },
        )
        .auto_concurrency(2)
        .priority(Priority::function(
            "dyn_prio",
            ("prio_boost",),
            |p: &f64| *p,
        ))
        .id();

    // T2: waits_for_launch + threaded gated, reads `boost` at launch, optionally passes
    // token back to capped Inbox (testing room reservation from reservation moment) and
    // optionally emits to Out. Higher priority (3.0) once launched, not while reserved.
    let h2 = Arc::clone(&hub);
    let t_reserved = b
        .transition(
            "ReservedWork",
            (
                TakeArc::new(staging).named("stage"),
                Param::<u32>::named("boost"),
                AskFiring,
            ),
            (
                inbox.named("back").passing_on("stage").at_least(0),
                out.named("out").at_least(0).at_most(1),
            ),
            move |tok: Lent<u32>,
                  boost: u32,
                  info: petritype::FiringInfo|
                  -> Result<(Option<PassOn<u32>>, Option<u32>), PlannedFailure> {
                let extra = match info.launch_value() {
                    Value::Number(n) => *n as u32,
                    Value::Bool(true) => 1,
                    _ => 0,
                };
                match h2.park(info.id()) {
                    FunctionAction::Succeed => Ok((Some(tok.pass_on()), Some(boost + extra))),
                    FunctionAction::SucceedTwo => Ok((None, Some(*tok + boost + extra))),
                    FunctionAction::ReturnEmpty => Ok((None, None)),
                    FunctionAction::Fail | FunctionAction::OutputFault => {
                        Err(PlannedFailure("reserved fail"))
                    }
                }
            },
        )
        .auto_concurrency(2)
        .waits_for_launch()
        .priority(3.0)
        .id();

    // T3: Threaded gated reader using SurveyArc on Shared (concurrent with ReadArc, blocks takers).
    let h3 = Arc::clone(&hub);
    let t_survey = b
        .transition(
            "SurveyShared",
            (
                TakeArc::new(staging).named("stage"),
                SurveyArc::new(shared).named("all_shared"),
                AskFiring,
            ),
            (out.named("out").at_least(0).at_most(1),),
            move |tok: Lent<u32>,
                  all_shared: Vec<&u32>,
                  info: petritype::FiringInfo|
                  -> Result<(Option<u32>,), PlannedFailure> {
                let sum: u32 = all_shared.iter().map(|v| **v).sum();
                match h3.park(info.id()) {
                    FunctionAction::Succeed | FunctionAction::SucceedTwo => Ok((Some(*tok + sum),)),
                    FunctionAction::ReturnEmpty => Ok((None,)),
                    FunctionAction::Fail | FunctionAction::OutputFault => {
                        Err(PlannedFailure("survey fail"))
                    }
                }
            },
        )
        .auto_concurrency(2)
        .priority(1.0)
        .id();

    // T4: Inline taker on Shared passing token back to Shared (keeps position & id),
    // guarded by `allow` parameter. Conflicts with concurrent readers on Shared!
    let t_shared_taker = b
        .transition(
            "SharedSelfLoop",
            (TakeArc::new(shared).named("x"),),
            (shared.named("x_back").passing_on("x"),),
            |x: Lent<u32>| (x.pass_on(),),
        )
        .guard(Guard::function("allow_guard", ("allow",), |a: &bool| *a))
        .inline()
        .priority(1.0)
        .id();

    // T5: Batch threaded gated transition (1..=3 items from Staging -> Out via pass_on,
    // reading Shared once).
    let h5 = Arc::clone(&hub);
    let t_batch = b
        .transition(
            "BatchShip",
            (
                TakeArc::new(staging).list_of(1).named("items"),
                ReadArc::new(shared).named("shared"),
                AskFiring,
            ),
            (out.named("out").passing_on("items"),),
            move |items: Vec<Lent<u32>>,
                  _shared: &u32,
                  info: petritype::FiringInfo|
                  -> Result<(Vec<PassOn<u32>>,), PlannedFailure> {
                assert_eq!(info.times(), Some(items.len() as u64));
                match h5.park(info.id()) {
                    FunctionAction::Fail => Err(PlannedFailure("batch fail")),
                    _ => Ok((items.into_iter().map(Lent::pass_on).collect(),)),
                }
            },
        )
        .batch_at_least(1)
        .batch_at_most(3)
        .priority(1.0)
        .id();

    // T6: Inline ResetArc from Staging -> capped Shared (exercises LeftBehind on Room limit!).
    let t_reset_drain = b
        .transition(
            "ResetDrain",
            (ResetArc::new(staging).at_least(1).named("all"),),
            (shared.named("to_shared").passing_on("all"),),
            |all: Vec<Lent<u32>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .inline()
        .priority(0.5)
        .id();

    let mut net = b.build().expect("core lifecycle net builds");
    net.check_kept_answers(true);
    net.record_events(true);

    CoreFixture {
        net,
        places: [inbox, shared, staging, out],
        transitions: [
            t_inline_pass,
            t_threaded_gate,
            t_reserved,
            t_survey,
            t_shared_taker,
            t_batch,
            t_reset_drain,
        ],
        reserved_t: t_reserved,
        hub,
        inline_queue,
    }
}

proptest! {
    #![proptest_config(config(32))]

    #[test]
    fn concurrent_gated_firing_lifecycle(
        inbox_seed in proptest::collection::vec(1u32..10, 2..=4),
        shared_seed in proptest::collection::vec(1u32..10, 1..=3),
        staging_seed in proptest::collection::vec(1u32..10, 0..=3),
        ops in proptest::collection::vec(arb_core_op(), 15..=40),
    ) {
        let CoreFixture {
            mut net,
            places,
            transitions,
            reserved_t,
            hub,
            inline_queue,
        } = build_core_fixture(&inbox_seed, &shared_seed, &staging_seed);

        let _guard = GateGuard::new(Arc::clone(&hub));
        let returns = Returns::of(&mut net);
        let mut audit = Audit::new(&net);
        audit.check(&mut net, Some(&hub), None, "init")?;

        for (step_idx, op) in ops.into_iter().enumerate() {
            let label = format!("core step {step_idx} ({op:?})");
            let mut ended_returns: Option<Vec<Firing>> = None;

            match op {
                CoreOp::QueueInline(choice) => {
                    inline_queue
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push_back(choice);
                }
                CoreOp::FireNamed { trans, threads } => {
                    let t = transitions[trans % transitions.len()];
                    if let Ok(Some(f)) = net.fire_with(t, launch_with_threads(threads)) {
                        audit.record_handle(f);
                    }
                }
                CoreOp::FireUnnamed { threads } => {
                    if let Ok(Some(f)) = net.fire_with(None, launch_with_threads(threads)) {
                        audit.record_handle(f);
                    }
                }
                CoreOp::Step { threads } => {
                    if let Ok(firings) = net.step_with(launch_with_threads(threads)) {
                        audit.record_handles(&firings);
                    }
                }
                CoreOp::LaunchReservedByTransition { val_kind, threads } => {
                    if let Ok(f) =
                        net.launch_with(reserved_t, launch_value(val_kind), launch_with_threads(threads))
                    {
                        audit.record_handle(f);
                    }
                }
                CoreOp::LaunchReservedById {
                    slot,
                    val_kind,
                    threads,
                } => {
                    let res = net.firings_reserved();
                    if !res.is_empty() {
                        let fid = res[slot % res.len()].firing;
                        if let Ok(f) =
                            net.launch_with(fid, launch_value(val_kind), launch_with_threads(threads))
                        {
                            audit.record_handle(f);
                        }
                    }
                }
                CoreOp::CancelReservedByTransition => {
                    if let Ok(f) = net.cancel(reserved_t) {
                        prop_assert_eq!(
                            f.outcome().and_then(Outcome::failure).map(|e| e.kind),
                            Some(FailureKind::Cancelled)
                        );
                        audit.record_handle(f);
                    }
                }
                CoreOp::CancelReservedById { slot } => {
                    let res = net.firings_reserved();
                    if !res.is_empty() {
                        let fid = res[slot % res.len()].firing;
                        let f = net.cancel(fid).map_err(|e| {
                            TestCaseError::fail(format!("{label}: cancel({fid:?}) failed: {e}"))
                        })?;
                        prop_assert_eq!(
                            f.outcome().and_then(Outcome::failure).map(|e| e.kind),
                            Some(FailureKind::Cancelled)
                        );
                        audit.record_handle(f);
                    }
                }
                CoreOp::ReleaseActiveGate {
                    slot,
                    action,
                    catch_up_after,
                } => {
                    let active_ids: BTreeSet<u64> = net
                        .firings_in_flight()
                        .into_iter()
                        .map(|f| f.firing.get())
                        .collect();
                    if hub
                        .release_matching(slot, action, |fid| active_ids.contains(&fid.get()))
                        .is_some()
                    {
                        returns.next();
                        if catch_up_after {
                            ended_returns = Some(net.catch_up().unwrap());
                        }
                    }
                }
                CoreOp::ReleaseAbandoned { catch_up_after } => {
                    let abandoned_ids: BTreeSet<u64> =
                        net.abandoned().into_iter().map(|a| a.firing.get()).collect();
                    let released = hub.release_all_matching(FunctionAction::Succeed, |fid| {
                        abandoned_ids.contains(&fid.get())
                    });
                    if released > 0 {
                        returns.take(released);
                        if catch_up_after {
                            ended_returns = Some(net.catch_up().unwrap());
                        }
                    }
                }
                CoreOp::CatchUp => {
                    ended_returns = Some(net.catch_up().unwrap());
                }
                CoreOp::CancelInFlight => {
                    let ended = net.cancel_in_flight();
                    prop_assert!(
                        net.firings_in_flight().is_empty()
                            && net.firings_reserved().is_empty()
                            && net.firings_between_tries().is_empty(),
                        "{}: cancel_in_flight left active firings",
                        label
                    );
                    ended_returns = Some(ended);
                }
                CoreOp::WaitSafe { slot } => {
                    // Pick a handle whose transition function is NOT
                    // currently parked at GateHub (reserved, already-ended,
                    // or already-returned) so wait never blocks on a gate.
                    let candidates: Vec<Firing> = audit
                        .handles
                        .values()
                        .filter(|f| !hub.is_parked(f.id()))
                        .cloned()
                        .collect();
                    if !candidates.is_empty() {
                        let target = candidates[slot % candidates.len()].clone();
                        let waited = net.wait(std::slice::from_ref(&target));
                        if let Ok(list) = waited {
                            prop_assert_eq!(list.len(), 1);
                            match &list[0] {
                                Waited::Reserved(f) => prop_assert!(f.is_reserved()),
                                Waited::BetweenTries(f) => prop_assert!(f.is_between_tries()),
                                other => prop_assert!(other.outcome().is_some()),
                            }
                        }
                    }
                }
                CoreOp::TryPut { place, val } => {
                    let p = places[place % places.len()];
                    let before_room = net.holding(p.id()).room;
                    let res = net.try_put(p, val);
                    if before_room == Some(0) {
                        prop_assert!(
                            matches!(res, Err(NetError::PlaceFull { .. } | NetError::BeingRead { .. })),
                            "{}: try_put into full place should fail PlaceFull or BeingRead, got {:?}",
                            label,
                            res
                        );
                    } else {
                        prop_assert!(
                            matches!(res, Ok(_) | Err(NetError::BeingRead { .. })),
                            "{}: try_put with room failed unexpectedly: {:?}",
                            label,
                            res
                        );
                    }
                }
                CoreOp::Remove { place, slot } => {
                    let p = places[place % places.len()];
                    let toks: Vec<TokenId> = net.tokens(p.id()).map(|(id, _)| id).collect();
                    if !toks.is_empty() {
                        let tid = toks[slot % toks.len()];
                        let _ = net.remove(p.id(), tid);
                    }
                }
                CoreOp::SetParamAllow(v) => {
                    net.set_param("allow", v).unwrap();
                }
                CoreOp::SetParamBoost(v) => {
                    net.set_param("boost", v).unwrap();
                }
                CoreOp::SetParamPrio(choice) => {
                    let prio = match choice % 3 {
                        0 => 0.25_f64,
                        1 => 1.5_f64,
                        _ => 4.0_f64,
                    };
                    net.set_param("prio_boost", prio).unwrap();
                }
                CoreOp::SwitchToggle { trans, on } => {
                    let t = transitions[trans % transitions.len()];
                    if on {
                        net.switch_on(t).unwrap();
                    } else {
                        net.switch_off(t).unwrap();
                    }
                }
                CoreOp::CheckSnapshot => {
                    check_snapshot_matches(&net, &label)?;
                }
            }

            audit.check(&mut net, Some(&hub), ended_returns.as_deref(), &label)?;
        }

        // Clean teardown: release any remaining parked functions, wait for
        // their returns, cancel everything, and audit the final quiescent
        // state.
        let released = hub.release_all_matching(FunctionAction::Succeed, |_| true);
        if released > 0 {
            returns.take(released);
        }
        let final_ended = net.cancel_in_flight();
        audit.check(&mut net, Some(&hub), Some(&final_ended), "teardown cancel")?;
        let final_catch = net.catch_up().unwrap();
        audit.check(&mut net, Some(&hub), Some(&final_catch), "teardown catch_up")?;
        prop_assert!(net.abandoned().is_empty());
        prop_assert_eq!(net.in_flight_summary().in_flight, 0);
        prop_assert_eq!(net.in_flight_summary().reserved, 0);
        prop_assert_eq!(net.in_flight_summary().between_tries, 0);
    }
}

// =============================================================================
// Suite 2: Tries & between-tries lifecycle
// =============================================================================

#[derive(Debug, Clone, Copy)]
enum PauseChoice {
    Zero,
    OneSec,
    FiveSecs,
    OverflowMax,
}

#[derive(Debug, Clone, Copy)]
enum TriesOp {
    QueueInlineOutcome(bool),
    FireNamed(usize),
    FireUnnamed,
    Step,
    LaunchReserved {
        slot: usize,
    },
    CancelByTransition,
    CancelByFiringId {
        slot: usize,
    },
    ReleaseGate {
        slot: usize,
        outcome: u8,
        catch_up_after: bool,
    },
    ReleaseAbandoned {
        catch_up_after: bool,
    },
    AdvanceNext,
    AdvanceBy(u64),
    MoveRealTime(u64),
    CatchUp,
    CancelInFlight,
    WaitSafe {
        slot: usize,
    },
    SetPause(PauseChoice),
    SetRetryOk(bool),
    SwitchToggle {
        trans: usize,
        on: bool,
    },
    TryPut {
        place: usize,
        val: u32,
    },
    Remove {
        place: usize,
        slot: usize,
    },
}

fn arb_pause_choice() -> impl Strategy<Value = PauseChoice> {
    prop_oneof![
        2 => Just(PauseChoice::Zero),
        3 => Just(PauseChoice::OneSec),
        2 => Just(PauseChoice::FiveSecs),
        2 => Just(PauseChoice::OverflowMax),
    ]
}

fn arb_tries_op() -> impl Strategy<Value = TriesOp> {
    prop_oneof![
        4 => any::<bool>().prop_map(TriesOp::QueueInlineOutcome),
        5 => (0usize..4).prop_map(TriesOp::FireNamed),
        3 => Just(TriesOp::FireUnnamed),
        3 => Just(TriesOp::Step),
        3 => (0usize..4).prop_map(|slot| TriesOp::LaunchReserved { slot }),
        2 => Just(TriesOp::CancelByTransition),
        3 => (0usize..4).prop_map(|slot| TriesOp::CancelByFiringId { slot }),
        5 => (0usize..4, 0u8..5, any::<bool>()).prop_map(
            |(slot, outcome, catch_up_after)| TriesOp::ReleaseGate {
                slot,
                outcome,
                catch_up_after,
            },
        ),
        3 => any::<bool>().prop_map(|catch_up_after| TriesOp::ReleaseAbandoned { catch_up_after }),
        4 => Just(TriesOp::AdvanceNext),
        4 => (0u64..=4).prop_map(TriesOp::AdvanceBy),
        3 => (1u64..=6).prop_map(TriesOp::MoveRealTime),
        5 => Just(TriesOp::CatchUp),
        2 => Just(TriesOp::CancelInFlight),
        2 => (0usize..6).prop_map(|slot| TriesOp::WaitSafe { slot }),
        3 => arb_pause_choice().prop_map(TriesOp::SetPause),
        3 => any::<bool>().prop_map(TriesOp::SetRetryOk),
        3 => (0usize..4, any::<bool>()).prop_map(|(trans, on)| TriesOp::SwitchToggle { trans, on }),
        3 => (0usize..3, 1u32..20).prop_map(|(place, val)| TriesOp::TryPut { place, val }),
        2 => (0usize..3, 0usize..6).prop_map(|(place, slot)| TriesOp::Remove { place, slot }),
    ]
}

struct TriesFixture {
    net: Net,
    hand: ManualTime,
    places: [PlaceRef<u32>; 3],
    transitions: [TransitionId; 4],
    threaded_t: TransitionId,
    hub: Arc<GateHub>,
    inline_outcomes: Arc<Mutex<VecDeque<bool>>>,
}

fn build_tries_fixture(orders_seed: &[u32], hold_seed: &[u32]) -> TriesFixture {
    let hub = GateHub::new();
    let inline_outcomes: Arc<Mutex<VecDeque<bool>>> = Arc::default();
    let hand = ManualTime::new(start_time());

    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start_time()).source(hand.clone()));
    b.exposed();

    let orders = b.place::<u32>("Orders");
    let hold = b.place::<u32>("Hold");
    let paid = b.place::<u32>("Paid");

    b.capacity(orders, 6);
    b.minimum(orders, 1);
    b.capacity(hold, 5);

    b.seed(orders, orders_seed.iter().copied());
    b.seed(hold, hold_seed.iter().copied());

    b.param("pause_secs", Duration::from_secs(2));
    b.param("retry_ok", true);

    // T0: Inline with zero wait between tries (retries immediately on next catch_up/call).
    let q0 = Arc::clone(&inline_outcomes);
    let t_inline_zero = b
        .transition(
            "InlineZeroWait",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid").passing_on("order"),),
            move |order: Lent<u32>| -> Result<(PassOn<u32>,), PlannedFailure> {
                let ok = q0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .pop_front()
                    .unwrap_or(false);
                if ok {
                    Ok((order.pass_on(),))
                } else {
                    Err(PlannedFailure("zero-wait retry"))
                }
            },
        )
        .inline()
        .tries(3)
        .wait_between_tries(Timing::after(Duration::ZERO))
        .id();

    // T1: Inline with parameterized wait (`pause_secs`), switched_off_when_failed(true),
    // outputting into capped `Hold` (room reserved across tries!).
    let q1 = Arc::clone(&inline_outcomes);
    let t_inline_param = b
        .transition(
            "InlineParamWait",
            (TakeArc::new(orders).named("order"),),
            (hold.named("held"),),
            move |order: Lent<u32>| -> Result<(u32,), PlannedFailure> {
                let ok = q1
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .pop_front()
                    .unwrap_or(false);
                if ok {
                    Ok((*order,))
                } else {
                    Err(PlannedFailure("param-wait retry"))
                }
            },
        )
        .inline()
        .auto_concurrency(2)
        .tries(4)
        .wait_between_tries(Timing::after(Parameter::named("pause_secs")))
        .switched_off_when_failed(true)
        .id();

    // T2: Threaded gated + waits_for_launch + doubling wait + net_time_deadline +
    // real_time_limit (driven deterministically by `ManualTime`). Also supports
    // `OutputFault` (returning 2 tokens on `at_most(1)`) which fails without retrying.
    let h2 = Arc::clone(&hub);
    let t_threaded_doubling = b
        .transition(
            "ThreadedDoubling",
            (TakeArc::new(hold).named("held"), AskFiring),
            (paid.named("paid").at_least(0).at_most(1),),
            move |held: Lent<u32>,
                  info: petritype::FiringInfo|
                  -> Result<(Vec<u32>,), PlannedFailure> {
                match h2.park(info.id()) {
                    FunctionAction::Fail => Err(PlannedFailure("threaded try fail")),
                    FunctionAction::OutputFault => Ok((vec![*held, *held + 1],)),
                    FunctionAction::ReturnEmpty => Ok((Vec::new(),)),
                    _ => Ok((vec![*held],)),
                }
            },
        )
        .auto_concurrency(2)
        .waits_for_launch()
        .tries(3)
        .wait_between_tries(Timing::doubling(Duration::from_secs(1)))
        .net_time_deadline(Timing::after(Duration::from_secs(6)))
        .real_time_limit(Duration::from_secs(5))
        .id();

    // T3: Batch + inline + tries + Timing::wait_function reading `retry_ok` param
    // (returns None when !retry_ok to exercise wait failure both initially and on rework).
    let q3 = Arc::clone(&inline_outcomes);
    let t_batch_tries = b
        .transition(
            "BatchTries",
            (TakeArc::new(orders).list_of(1).named("orders"), AskFiring),
            (paid.named("paid").passing_on("orders"),),
            move |items: Vec<Lent<u32>>,
                  info: petritype::FiringInfo|
                  -> Result<(Vec<PassOn<u32>>,), PlannedFailure> {
                assert_eq!(info.times(), Some(items.len() as u64));
                let ok = q3
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .pop_front()
                    .unwrap_or(false);
                if ok {
                    Ok((items.into_iter().map(Lent::pass_on).collect(),))
                } else {
                    Err(PlannedFailure("batch try fail"))
                }
            },
        )
        .inline()
        .batch_at_least(1)
        .batch_at_most(2)
        .tries(3)
        .wait_between_tries(Timing::wait_function(
            "param_wait",
            ("retry_ok",),
            |start: SystemTime, try_number: u32, ok: &bool| {
                if *ok {
                    start.checked_add(Duration::from_secs(u64::from(try_number)))
                } else {
                    None
                }
            },
        ))
        .id();

    let mut net = b.build().expect("tries lifecycle net builds");
    net.check_kept_answers(true);
    net.record_events(true);

    TriesFixture {
        net,
        hand,
        places: [orders, hold, paid],
        transitions: [
            t_inline_zero,
            t_inline_param,
            t_threaded_doubling,
            t_batch_tries,
        ],
        threaded_t: t_threaded_doubling,
        hub,
        inline_outcomes,
    }
}

proptest! {
    #![proptest_config(config(32))]

    #[test]
    fn tries_and_between_tries_lifecycle(
        orders_seed in proptest::collection::vec(1u32..10, 2..=4),
        hold_seed in proptest::collection::vec(1u32..10, 1..=3),
        ops in proptest::collection::vec(arb_tries_op(), 15..=40),
    ) {
        let TriesFixture {
            mut net,
            hand,
            places,
            transitions,
            threaded_t,
            hub,
            inline_outcomes,
        } = build_tries_fixture(&orders_seed, &hold_seed);

        let _guard = GateGuard::new(Arc::clone(&hub));
        let returns = Returns::of(&mut net);
        let mut audit = Audit::new(&net);
        audit.check(&mut net, Some(&hub), None, "tries init")?;

        for (step_idx, op) in ops.into_iter().enumerate() {
            let label = format!("tries step {step_idx} ({op:?})");
            let mut ended_returns: Option<Vec<Firing>> = None;

            match op {
                TriesOp::QueueInlineOutcome(ok) => {
                    inline_outcomes
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push_back(ok);
                }
                TriesOp::FireNamed(idx) => {
                    let t = transitions[idx % transitions.len()];
                    if let Ok(Some(f)) = net.fire(t) {
                        audit.record_handle(f);
                    }
                }
                TriesOp::FireUnnamed => {
                    if let Ok(Some(f)) = net.fire(None) {
                        audit.record_handle(f);
                    }
                }
                TriesOp::Step => {
                    if let Ok(firings) = net.step() {
                        audit.record_handles(&firings);
                    }
                }
                TriesOp::LaunchReserved { slot } => {
                    let res = net.firings_reserved();
                    if !res.is_empty() {
                        let fid = res[slot % res.len()].firing;
                        if let Ok(f) = net.launch(fid, Value::None) {
                            audit.record_handle(f);
                        }
                    }
                }
                TriesOp::CancelByTransition => {
                    // Must cancel oldest reservation and pass between-tries by (rule 24).
                    let reserved_ids: BTreeSet<u64> = net
                        .firings_reserved()
                        .into_iter()
                        .filter(|r| r.transition == threaded_t)
                        .map(|r| r.firing.get())
                        .collect();
                    let res = net.cancel(threaded_t);
                    if reserved_ids.is_empty() {
                        prop_assert!(
                            matches!(res, Err(NetError::NotReserved(_))),
                            "{}: cancel(transition) with no reservation should return NotReserved, got {:?}",
                            label,
                            res
                        );
                    } else if let Ok(f) = res {
                        prop_assert!(
                            reserved_ids.contains(&f.id().get()),
                            "{}: cancel(transition) cancelled non-reserved firing {:?}",
                            label,
                            f.id()
                        );
                        audit.record_handle(f);
                    }
                }
                TriesOp::CancelByFiringId { slot } => {
                    // Target either a between-tries firing or a reserved firing.
                    let mut targets: Vec<FiringId> = net
                        .firings_between_tries()
                        .into_iter()
                        .map(|f| f.firing)
                        .collect();
                    targets.extend(net.firings_reserved().into_iter().map(|f| f.firing));
                    if !targets.is_empty() {
                        let fid = targets[slot % targets.len()];
                        if let Ok(f) = net.cancel(fid) {
                            prop_assert_eq!(
                                f.outcome().and_then(Outcome::failure).map(|e| e.kind),
                                Some(FailureKind::Cancelled)
                            );
                            audit.record_handle(f);
                        }
                    }
                }
                TriesOp::ReleaseGate {
                    slot,
                    outcome,
                    catch_up_after,
                } => {
                    let active_ids: BTreeSet<u64> = net
                        .firings_in_flight()
                        .into_iter()
                        .map(|f| f.firing.get())
                        .collect();
                    let action = match outcome % 5 {
                        0 | 1 => FunctionAction::Succeed,
                        2 | 3 => FunctionAction::Fail,
                        _ => FunctionAction::OutputFault,
                    };
                    if hub
                        .release_matching(slot, action, |fid| active_ids.contains(&fid.get()))
                        .is_some()
                    {
                        returns.next();
                        if catch_up_after {
                            ended_returns = Some(net.catch_up().unwrap());
                        }
                    }
                }
                TriesOp::ReleaseAbandoned { catch_up_after } => {
                    let abandoned_ids: BTreeSet<u64> =
                        net.abandoned().into_iter().map(|a| a.firing.get()).collect();
                    let released = hub.release_all_matching(FunctionAction::Fail, |fid| {
                        abandoned_ids.contains(&fid.get())
                    });
                    if released > 0 {
                        returns.take(released);
                        if catch_up_after {
                            ended_returns = Some(net.catch_up().unwrap());
                        }
                    }
                }
                TriesOp::AdvanceNext => {
                    let _ = net.advance();
                }
                TriesOp::AdvanceBy(secs) => {
                    let _ = net.advance_by(Duration::from_secs(secs));
                }
                TriesOp::MoveRealTime(secs) => {
                    hand.move_on(Duration::from_secs(secs));
                }
                TriesOp::CatchUp => {
                    ended_returns = Some(net.catch_up().unwrap());
                }
                TriesOp::CancelInFlight => {
                    let ended = net.cancel_in_flight();
                    prop_assert!(
                        net.firings_in_flight().is_empty()
                            && net.firings_reserved().is_empty()
                            && net.firings_between_tries().is_empty()
                    );
                    ended_returns = Some(ended);
                }
                TriesOp::WaitSafe { slot } => {
                    // Safe to wait on reserved, between-tries (still clock), or ended handles
                    // when no abandoned function holds them up and their
                    // transition function isn't parked.
                    let candidates: Vec<Firing> = audit
                        .handles
                        .values()
                        .filter(|f| {
                            !hub.is_parked(f.id())
                                && (f.is_reserved() || f.is_between_tries() || f.outcome().is_some())
                        })
                        .cloned()
                        .collect();
                    if !candidates.is_empty() {
                        let target = candidates[slot % candidates.len()].clone();
                        // Avoid calling wait if target is between-tries on a threaded transition
                        // whose next_try_at <= now (would launch a new parked thread inside wait).
                        let due_threaded = net.firings_between_tries().iter().any(|b| {
                            b.firing == target.id()
                                && b.transition == threaded_t
                                && b.next_try_at <= net.now()
                        });
                        if !due_threaded {
                            let _ = net.wait(std::slice::from_ref(&target));
                        }
                    }
                }
                TriesOp::SetPause(choice) => {
                    let dur = match choice {
                        PauseChoice::Zero => Duration::ZERO,
                        PauseChoice::OneSec => Duration::from_secs(1),
                        PauseChoice::FiveSecs => Duration::from_secs(5),
                        PauseChoice::OverflowMax => Duration::from_secs(1 << 63),
                    };
                    net.set_param("pause_secs", dur).unwrap();
                }
                TriesOp::SetRetryOk(ok) => {
                    net.set_param("retry_ok", ok).unwrap();
                }
                TriesOp::SwitchToggle { trans, on } => {
                    let t = transitions[trans % transitions.len()];
                    if on {
                        net.switch_on(t).unwrap();
                    } else {
                        net.switch_off(t).unwrap();
                    }
                }
                TriesOp::TryPut { place, val } => {
                    let p = places[place % places.len()];
                    let _ = net.try_put(p, val);
                }
                TriesOp::Remove { place, slot } => {
                    let p = places[place % places.len()];
                    let toks: Vec<TokenId> = net.tokens(p.id()).map(|(id, _)| id).collect();
                    if !toks.is_empty() {
                        let _ = net.remove(p.id(), toks[slot % toks.len()]);
                    }
                }
            }

            audit.check(&mut net, Some(&hub), ended_returns.as_deref(), &label)?;
        }

        // Clean teardown.
        let released = hub.release_all_matching(FunctionAction::Fail, |_| true);
        if released > 0 {
            returns.take(released);
        }
        let final_ended = net.cancel_in_flight();
        audit.check(&mut net, Some(&hub), Some(&final_ended), "tries teardown cancel")?;
        let final_catch = net.catch_up().unwrap();
        audit.check(&mut net, Some(&hub), Some(&final_catch), "tries teardown catch_up")?;
        prop_assert!(net.abandoned().is_empty());
    }
}

// =============================================================================
// Suite 3: Snapshot / restore / duplicate round-trip (`#[cfg(feature = "serde")]`)
// =============================================================================

#[cfg(feature = "serde")]
mod serde_roundtrip {
    use super::*;
    use petritype::{BuildError, CommandError, Params, Templates};

    #[derive(Debug, Clone, Copy)]
    enum SerdeOp {
        FireNamed(usize),
        FireUnnamed,
        Step,
        LaunchReserved { val_kind: u8 },
        CancelReserved,
        TryPut { place: usize, val: u32 },
        Remove { place: usize, slot: usize },
        SetScale(u32),
        SetAllow(bool),
        SwitchToggle { trans: usize, on: bool },
        CancelInFlight,
    }

    fn arb_serde_op() -> impl Strategy<Value = SerdeOp> {
        prop_oneof![
            5 => (0usize..5).prop_map(SerdeOp::FireNamed),
            4 => Just(SerdeOp::FireUnnamed),
            3 => Just(SerdeOp::Step),
            3 => (0u8..4).prop_map(|val_kind| SerdeOp::LaunchReserved { val_kind }),
            2 => Just(SerdeOp::CancelReserved),
            4 => (0usize..4, 1u32..25).prop_map(|(place, val)| SerdeOp::TryPut { place, val }),
            3 => (0usize..4, 0usize..6).prop_map(|(place, slot)| SerdeOp::Remove { place, slot }),
            3 => (0u32..4).prop_map(SerdeOp::SetScale),
            2 => any::<bool>().prop_map(SerdeOp::SetAllow),
            3 => (0usize..5, any::<bool>()).prop_map(|(trans, on)| SerdeOp::SwitchToggle { trans, on }),
            1 => Just(SerdeOp::CancelInFlight),
        ]
    }

    fn build_template_net(params: &Params) -> Result<Net, BuildError> {
        let scale = params
            .get("scale")
            .and_then(|v| v.as_u64())
            .map(|v| v as u32)
            .unwrap_or(1);
        let allow = params
            .get("allow")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);

        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(start_time()));
        b.exposed();

        let a = b.place::<u32>("A");
        let bp = b.place::<u32>("B");
        let c = b.place::<u32>("C");
        let d = b.place::<u32>("D");

        for p in [a, bp, c, d] {
            b.serializable(p);
        }
        b.capacity(a, 6);
        b.minimum(a, 1);
        b.capacity(bp, 5);

        b.param("scale", scale);
        b.param("allow", allow);

        // T0: MoveAB (inline, uses `scale`)
        b.transition(
            "MoveAB",
            (TakeArc::new(a).named("a"), Param::<u32>::named("scale")),
            (bp.named("b"),),
            |x: Lent<u32>, s: u32| (*x + s,),
        )
        .inline()
        .priority(2.0);

        // T1: PassBC (inline, guarded by `allow`, passes on)
        b.transition(
            "PassBC",
            (TakeArc::new(bp).named("b"),),
            (c.named("c").passing_on("b"),),
            |x: Lent<u32>| (x.pass_on(),),
        )
        .guard(Guard::function("allow_guard", ("allow",), |ok: &bool| *ok))
        .inline()
        .priority(1.5);

        // T2: ReserveCA (inline, waits_for_launch, reads launch value)
        b.transition(
            "ReserveCA",
            (TakeArc::new(c).named("c"), AskFiring),
            (a.named("a"),),
            |x: Lent<u32>, info: petritype::FiringInfo| {
                let extra = match info.launch_value() {
                    Value::Number(n) => *n as u32,
                    Value::Bool(true) => 1,
                    _ => 0,
                };
                (*x + extra,)
            },
        )
        .inline()
        .waits_for_launch()
        .auto_concurrency(2)
        .priority(1.0);

        // T3: BatchAD (inline, batch 1..=2, passes on)
        b.transition(
            "BatchAD",
            (TakeArc::new(a).list_of(1).named("items"),),
            (d.named("d").passing_on("items"),),
            |items: Vec<Lent<u32>>| (items.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .inline()
        .batch_at_least(1)
        .batch_at_most(2)
        .priority(0.5);

        // T4: MaybeFailB (inline, fails when scale == 0 so failed counts are exercised)
        b.transition(
            "MaybeFailB",
            (TakeArc::new(bp).named("b"), Param::<u32>::named("scale")),
            (c.named("c").passing_on("b"),),
            |x: Lent<u32>, s: u32| -> Result<(PassOn<u32>,), PlannedFailure> {
                if s == 0 {
                    Err(PlannedFailure("scale is zero"))
                } else {
                    Ok((x.pass_on(),))
                }
            },
        )
        .inline()
        .priority(0.25);

        b.build()
    }

    fn templates() -> Templates {
        let mut t = Templates::new();
        t.register("Lifecycle", build_template_net);
        t
    }

    const PLACE_NAMES: [&str; 4] = ["A", "B", "C", "D"];
    const TRANS_NAMES: [&str; 5] = ["MoveAB", "PassBC", "ReserveCA", "BatchAD", "MaybeFailB"];

    fn apply_serde_op(net: &mut Net, op: SerdeOp) -> bool {
        match op {
            SerdeOp::FireNamed(idx) => {
                let t = net
                    .transition_named(TRANS_NAMES[idx % TRANS_NAMES.len()])
                    .unwrap();
                net.fire(t).is_ok()
            }
            SerdeOp::FireUnnamed => net.fire(None).is_ok(),
            SerdeOp::Step => net.step().is_ok(),
            SerdeOp::LaunchReserved { val_kind } => {
                let t = net.transition_named("ReserveCA").unwrap();
                net.launch(t, launch_value(val_kind)).is_ok()
            }
            SerdeOp::CancelReserved => {
                let t = net.transition_named("ReserveCA").unwrap();
                net.cancel(t).is_ok()
            }
            SerdeOp::TryPut { place, val } => {
                let p = net
                    .place_ref::<u32>(PLACE_NAMES[place % PLACE_NAMES.len()])
                    .unwrap();
                net.try_put(p, val).is_ok()
            }
            SerdeOp::Remove { place, slot } => {
                let pid = net
                    .place_named(PLACE_NAMES[place % PLACE_NAMES.len()])
                    .unwrap();
                let toks: Vec<TokenId> = net.tokens(pid).map(|(id, _)| id).collect();
                if toks.is_empty() {
                    false
                } else {
                    net.remove(pid, toks[slot % toks.len()]).is_ok()
                }
            }
            SerdeOp::SetScale(s) => net.set_param("scale", s).is_ok(),
            SerdeOp::SetAllow(a) => net.set_param("allow", a).is_ok(),
            SerdeOp::SwitchToggle { trans, on } => {
                let t = net
                    .transition_named(TRANS_NAMES[trans % TRANS_NAMES.len()])
                    .unwrap();
                if on {
                    net.switch_on(t).is_ok()
                } else {
                    net.switch_off(t).is_ok()
                }
            }
            SerdeOp::CancelInFlight => {
                let _ = net.cancel_in_flight();
                true
            }
        }
    }

    fn assert_nets_agree(a: &Net, b: &Net, label: &str) -> Result<(), TestCaseError> {
        prop_assert_eq!(
            a.export_marking().unwrap(),
            b.export_marking().unwrap(),
            "{}: marking mismatch",
            label
        );
        prop_assert_eq!(
            a.param::<u32>("scale"),
            b.param::<u32>("scale"),
            "{}: scale param mismatch",
            label
        );
        prop_assert_eq!(
            a.param::<bool>("allow"),
            b.param::<bool>("allow"),
            "{}: allow param mismatch",
            label
        );
        prop_assert_eq!(
            a.in_flight_summary(),
            b.in_flight_summary(),
            "{}: in_flight_summary mismatch",
            label
        );
        let enabled_names = |n: &Net| -> Vec<String> {
            n.enabled()
                .into_iter()
                .map(|tid| {
                    n.transitions()
                        .find(|(id, _)| *id == tid)
                        .unwrap()
                        .1
                        .name
                        .to_owned()
                })
                .collect()
        };
        prop_assert_eq!(
            enabled_names(a),
            enabled_names(b),
            "{}: enabled mismatch",
            label
        );
        for &name in &TRANS_NAMES {
            let ta = a.transition_named(name).unwrap();
            let tb = b.transition_named(name).unwrap();
            prop_assert_eq!(
                a.is_switched_on(ta),
                b.is_switched_on(tb),
                "{}: switched_on({}) mismatch",
                label,
                name
            );
            prop_assert_eq!(
                a.transition_status(ta).unwrap().enabling_degree,
                b.transition_status(tb).unwrap().enabling_degree,
                "{}: enabling_degree({}) mismatch",
                label,
                name
            );
        }
        for &pname in &PLACE_NAMES {
            let pa = a.place_named(pname).unwrap();
            let pb = b.place_named(pname).unwrap();
            prop_assert_eq!(
                a.holding(pa),
                b.holding(pb),
                "{}: holding({}) mismatch",
                label,
                pname
            );
        }
        Ok(())
    }

    proptest! {
        #![proptest_config(config(48))]

        #[test]
        fn serde_snapshot_restore_duplicate_roundtrip(
            seed_a in proptest::collection::vec(1u32..10, 1..=4),
            seed_b in proptest::collection::vec(1u32..10, 0..=3),
            seed_c in proptest::collection::vec(1u32..10, 0..=3),
            prefix in proptest::collection::vec(arb_serde_op(), 8..=20),
            suffix in proptest::collection::vec(arb_serde_op(), 8..=18),
        ) {
            let reg = templates();
            let mut orig = reg.build("Lifecycle", &Params::new()).unwrap();
            orig.check_kept_answers(true);
            orig.record_events(true);
            let pa = orig.place_ref::<u32>("A").unwrap();
            let pb = orig.place_ref::<u32>("B").unwrap();
            let pc = orig.place_ref::<u32>("C").unwrap();
            orig.extend(pa, seed_a);
            orig.extend(pb, seed_b);
            orig.extend(pc, seed_c);

            let mut audit = Audit::new(&orig);
            orig.drain_events().for_each(drop);
            audit.check(&mut orig, None, None, "serde init")?;

            // Phase 1: mutate and fire.
            for (i, op) in prefix.into_iter().enumerate() {
                apply_serde_op(&mut orig, op);
                audit.check(&mut orig, None, None, &format!("serde prefix {i}"))?;
            }

            // If reservations exist mid-flight, verify save/duplicate capture landed work
            // and `import_marking` refuses while reserved.
            if !orig.firings_reserved().is_empty() {
                let mid_saved = orig.to_json().unwrap();
                let mid_restored = reg.restore(mid_saved).unwrap();
                let mid_dup = orig.duplicate().unwrap();
                for copy in [&mid_restored, &mid_dup] {
                    prop_assert_eq!(copy.in_flight_summary().reserved, 0);
                    prop_assert_eq!(copy.counts().unended(), 0);
                    prop_assert_eq!(copy.counts().landed, orig.counts().landed);
                    prop_assert_eq!(copy.counts().failed, orig.counts().failed);
                }
                let marking = orig.export_marking().unwrap();
                let err = orig.import_marking(&marking).unwrap_err();
                prop_assert!(
                    matches!(err, CommandError::Net(NetError::InFlight { .. })),
                    "import_marking while reserved should fail with InFlight, got {:?}",
                    err
                );
            }

            // Settle reservations so original, restored, and duplicate start from identical quiescent state.
            let settled = orig.cancel_in_flight();
            audit.check(&mut orig, None, Some(&settled), "serde settle")?;

            // Round-trip through JSON save/restore, `duplicate()`, and marking export/import.
            let saved = orig.to_json().unwrap();
            let mut restored = reg.restore(saved.clone()).unwrap();
            restored.check_kept_answers(true);
            restored.record_events(true);

            let mut duplicated = orig.duplicate().unwrap();
            duplicated.check_kept_answers(true);
            duplicated.record_events(true);

            // Also verify `export_marking` -> `import_marking` into a fresh net matches marking.
            let mut imported = reg.build("Lifecycle", &Params::new()).unwrap();
            imported.check_kept_answers(true);
            imported.import_marking(&orig.export_marking().unwrap()).unwrap();
            prop_assert_eq!(
                imported.export_marking().unwrap(),
                orig.export_marking().unwrap()
            );

            // Restored and duplicated match original on everything, including counts!
            let expected_counts = Counts {
                reserved: orig.counts().landed + orig.counts().failed,
                launched: orig.counts().landed + orig.counts().failed,
                landed: orig.counts().landed,
                failed: orig.counts().failed,
            };
            // A net the same code built, with no template, given the same state
            // and duplicated.
            let mut by_code = build_template_net(&Params::new()).unwrap();
            by_code.load_saved(&saved).unwrap();
            let mut by_code = by_code.duplicate().unwrap();
            by_code.check_kept_answers(true);
            by_code.record_events(true);
            assert_nets_agree(&orig, &by_code, "after a copy with no template")?;
            prop_assert_eq!(by_code.counts(), expected_counts);
            for (kind, copy) in [("restored", &restored), ("duplicated", &duplicated)] {
                assert_nets_agree(&orig, copy, &format!("after {kind}"))?;
                prop_assert_eq!(copy.counts(), expected_counts, "{}: counts mismatch", kind);
                prop_assert_eq!(
                    &copy.to_json().unwrap(),
                    &saved,
                    "{}: re-serialized JSON mismatch",
                    kind
                );
            }

            // Phase 2: run suffix in lockstep on original, restored, and duplicated.
            let mut audit_restored = Audit::new(&restored);
            let mut audit_dup = Audit::new(&duplicated);
            let mut audit_code = Audit::new(&by_code);

            for (i, op) in suffix.into_iter().enumerate() {
                let r_orig = apply_serde_op(&mut orig, op);
                let r_rest = apply_serde_op(&mut restored, op);
                let r_dup = apply_serde_op(&mut duplicated, op);
                let r_code = apply_serde_op(&mut by_code, op);

                let label = format!("serde suffix {i} ({op:?})");
                prop_assert_eq!(r_orig, r_rest, "{}: orig vs restored ok-status mismatch", label);
                prop_assert_eq!(r_orig, r_dup, "{}: orig vs duplicated ok-status mismatch", label);

                audit.check(&mut orig, None, None, &format!("{label} orig"))?;
                audit_restored.check(&mut restored, None, None, &format!("{label} restored"))?;
                prop_assert_eq!(r_orig, r_code, "{}: orig vs by code ok-status mismatch", label);
                audit_code.check(&mut by_code, None, None, &format!("{label} by code"))?;
                assert_nets_agree(&orig, &by_code, &format!("{label} orig vs by code"))?;
                audit_dup.check(&mut duplicated, None, None, &format!("{label} dup"))?;

                assert_nets_agree(&orig, &restored, &format!("{label} orig vs restored"))?;
                assert_nets_agree(&orig, &duplicated, &format!("{label} orig vs duplicated"))?;
                check_snapshot_matches(&restored, &format!("{label} snap"))?;
            }
        }
    }
}
