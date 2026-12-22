//! Stage 3 property tests: simulated clock, timing, deadlines, and retries.
//!
//! Randomized action-sequence (`Vec<Op>`) state machines driven entirely by
//! `ManualTime` (zero wall-clock sleeps), with `check_kept_answers(true)` and
//! `record_events(true)` enabled on every net:
//!
//! 1. **Still clock (`rate == 0`) & advance laws (`rules/time.md`)**:
//!    Fixed `Timing::after`, parameterized `Timing::after`, `Timing::every` (with
//!    anchor), `Timing::daily_at`, `Timing::function` (normal, sub-ms, negative
//!    clamped to start, `None`, past `last_instant`), and untimed transitions.
//!    Verified against an exact nanosecond shadow clock model covering zero-length
//!    advances, sub-ms precision, `DueFirst`, `BeforeNow`, `PastLastInstant`,
//!    `NothingDue`, `next_due` agreement, and readiness `until` expiration, with
//!    `Picky`, above the rest, whose guard may fail as its enabling degree is
//!    worked out, and the status of each transition its entry in the listing
//!    throughout.
//! 2. **External-state recheck & kept-answer expiry (`until: Some(t)`)**:
//!    `ExternalState::recheck_every` (whole-ms and sub-ms intervals) beside a
//!    parameterized timed transition on a still clock, verifying `until` expiry,
//!    `DueFirst` holding `advance*` at the recheck instant, and re-asking on
//!    reads/choices without prematurely clearing the recheck in the auditor.
//! 3. **Moving clock (`rate > 0`), rate changes, and sub-ms precision**:
//!    Dynamic `ManualTime::move_on`, `set_clock_rate` across `0.0`, fractional,
//!    `1.0`, fast, and invalid rates, `advance*` under moving vs still rules,
//!    late firings, and an exact shadow `Reading` model.
//! 4. **Deadlines, real-time limits, and parameterized between-tries waits**:
//!    Mixed threaded gated functions (`GateHub` + RAII `GateGuard`) and
//!    inline functions with `net_time_deadline`, `real_time_limit`,
//!    `tries > 1`, parameterized `wait_between_tries` (shrinking,
//!    lengthening, overflowing, and failing `wait_function`),
//!    `waits_for_launch` + `launch_with` + `cancel`, and `catch_up` /
//!    `cancel_in_flight` sweep completeness and exact-once returns.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use proptest::prelude::*;

use petritype::control::Value;
use petritype::{
    AskFiring, Clock, Counts, Does, DueKind, Event, ExternalState, FailureKind, Firing, FiringId,
    FiringInfo, Guard, Launch, Lent, ManualTime, Net, NetBuilder, NetError, Outcome, Parameter,
    PassOn, PlaceId, PlaceRef, TakeArc, Timing, TokenId, TransitionId, Waiting,
};

use crate::common::{config, start_time};
use crate::support::gate::{PATIENCE, Returns};

/// The last instant a net's clock keeps: 9999-12-31T23:59:59.999Z.
fn last_instant() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(253_402_300_799_999)
}

/// Rounds `time` down to a whole millisecond (matching `clock::whole_milliseconds_down`).
fn floor_ms(time: SystemTime) -> SystemTime {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => time - Duration::from_nanos(u64::from(after.subsec_nanos() % 1_000_000)),
        Err(before) => {
            let over = before.duration().subsec_nanos() % 1_000_000;
            if over == 0 {
                time
            } else {
                time.checked_sub(Duration::from_nanos(u64::from(1_000_000 - over)))
                    .unwrap_or(time)
            }
        }
    }
}

/// Rounds `time` up to a whole millisecond (matching `clock::whole_milliseconds_up`).
fn ceil_ms(time: SystemTime) -> SystemTime {
    let down = floor_ms(time);
    if down == time {
        time
    } else {
        down.checked_add(Duration::from_millis(1)).unwrap_or(down)
    }
}

/// Checks that `time` is a whole millisecond and within `[UNIX_EPOCH, last_instant()]`.
fn is_whole_ms(time: SystemTime) -> bool {
    floor_ms(time) == time && time >= SystemTime::UNIX_EPOCH && time <= last_instant()
}

/// Matches `clock::nanoseconds` for exact moving-clock shadow calculations.
fn nanos_f64(nanos: f64) -> Duration {
    if nanos >= u64::MAX as f64 {
        Duration::MAX
    } else {
        Duration::from_nanos(nanos as u64)
    }
}

/// Asserts that `res` is `Ok(expected)`, preserving error details on failure.
fn assert_ok_time(
    res: Result<SystemTime, NetError>,
    expected: SystemTime,
    context: &str,
) -> Result<(), TestCaseError> {
    match res {
        Ok(got) => {
            prop_assert_eq!(got, expected, "{}", context);
            Ok(())
        }
        Err(err) => Err(TestCaseError::fail(format!(
            "{context}: expected Ok({expected:?}), got Err({err:?})"
        ))),
    }
}

// =============================================================================
// Suite 1: Still clock (`rate == 0`) & advance laws (`rules/time.md`)
// =============================================================================

#[derive(Debug, Clone, Copy)]
enum StillAdvanceBy {
    Zero,
    SubMs(u64),
    ExactToDue,
    HalfToDue,
    JustBeforeDueUs(u64),
    JustPastDueUs(u64),
    FixedMs(u64),
    OverflowMax,
}

#[derive(Debug, Clone, Copy)]
enum StillAdvanceTo {
    Now,
    BeforeNowMs(u64),
    BeforeNowUs(u64),
    ExactDue,
    MidToDue,
    PastDueNanos(u64),
    PastDueUs(u64),
    PastDueMs(u64),
    PastLastInstant,
}

#[derive(Debug, Clone, Copy)]
enum WaitParam {
    Zero,
    Ms(u64),
    SubMsUs(u64),
    OverflowMax,
}

#[derive(Debug, Clone, Copy)]
enum StillOp {
    Advance,
    AdvanceBy(StillAdvanceBy),
    AdvanceTo(StillAdvanceTo),
    SetWaitParam(WaitParam),
    SetFnMode(i32),
    FireNamed(usize),
    FireUnnamed,
    Step,
    CatchUp,
    TryPut { place: usize, val: u32 },
    Remove { place: usize, slot: usize },
    SwitchToggle { trans: usize, on: bool },
    PickyPut(u32),
    PickyFails(bool),
}

fn arb_still_advance_by() -> impl Strategy<Value = StillAdvanceBy> {
    prop_oneof![
        3 => Just(StillAdvanceBy::Zero),
        4 => prop_oneof![Just(1u64), Just(250), Just(500), Just(999)]
            .prop_map(StillAdvanceBy::SubMs),
        4 => Just(StillAdvanceBy::ExactToDue),
        3 => Just(StillAdvanceBy::HalfToDue),
        3 => prop_oneof![Just(1u64), Just(500)].prop_map(StillAdvanceBy::JustBeforeDueUs),
        3 => prop_oneof![Just(1u64), Just(500), Just(1_500)]
            .prop_map(StillAdvanceBy::JustPastDueUs),
        4 => prop_oneof![Just(1u64), Just(200), Just(500), Just(1_200), Just(3_000)]
            .prop_map(StillAdvanceBy::FixedMs),
        1 => Just(StillAdvanceBy::OverflowMax),
    ]
}

fn arb_still_advance_to() -> impl Strategy<Value = StillAdvanceTo> {
    prop_oneof![
        3 => Just(StillAdvanceTo::Now),
        2 => (1u64..=20).prop_map(StillAdvanceTo::BeforeNowMs),
        2 => prop_oneof![Just(1u64), Just(500)].prop_map(StillAdvanceTo::BeforeNowUs),
        4 => Just(StillAdvanceTo::ExactDue),
        3 => Just(StillAdvanceTo::MidToDue),
        2 => Just(StillAdvanceTo::PastDueNanos(1)),
        2 => Just(StillAdvanceTo::PastDueUs(500)),
        2 => (1u64..=20).prop_map(StillAdvanceTo::PastDueMs),
        1 => Just(StillAdvanceTo::PastLastInstant),
    ]
}

fn arb_wait_param() -> impl Strategy<Value = WaitParam> {
    prop_oneof![
        3 => Just(WaitParam::Zero),
        5 => prop_oneof![Just(100u64), Just(400), Just(900), Just(2_500)]
            .prop_map(WaitParam::Ms),
        3 => prop_oneof![Just(250u64), Just(1_500)].prop_map(WaitParam::SubMsUs),
        2 => Just(WaitParam::OverflowMax),
    ]
}

fn arb_still_op() -> impl Strategy<Value = StillOp> {
    prop_oneof![
        6 => Just(StillOp::Advance),
        7 => arb_still_advance_by().prop_map(StillOp::AdvanceBy),
        7 => arb_still_advance_to().prop_map(StillOp::AdvanceTo),
        5 => arb_wait_param().prop_map(StillOp::SetWaitParam),
        4 => (0i32..=5).prop_map(StillOp::SetFnMode),
        6 => (0usize..7).prop_map(StillOp::FireNamed),
        5 => Just(StillOp::FireUnnamed),
        4 => Just(StillOp::Step),
        2 => Just(StillOp::CatchUp),
        3 => (0usize..2, 1u32..50).prop_map(|(place, val)| StillOp::TryPut { place, val }),
        2 => (0usize..2, 0usize..6).prop_map(|(place, slot)| StillOp::Remove { place, slot }),
        4 => (0usize..7, any::<bool>()).prop_map(|(trans, on)| StillOp::SwitchToggle { trans, on }),
        3 => (0u32..3).prop_map(StillOp::PickyPut),
        3 => any::<bool>().prop_map(StillOp::PickyFails),
    ]
}

struct StillFixture {
    net: Net,
    places: [PlaceRef<u32>; 3],
    timed: [TransitionId; 5],
    untimed: TransitionId,
    /// `Picky`, of priority 7, which may fire twice at once.
    picky: TransitionId,
    picky_in: PlaceRef<u32>,
    /// Whether `Picky`'s guard is to fail for any token but 0: the machine
    /// sets the parameter `picky_fails` so only while the oldest token of
    /// `PickyIn` is 0 ([`StillFixture::pick`]), so that it fails only as
    /// `Picky`'s enabling degree is worked out, which no choice and no
    /// reading but a status asks.
    picky_fails: bool,
    all_transitions: [TransitionId; 7],
}

/// What `Picky`'s guard panics with.
const PICKY_FAILS: &str = "Picky's guard fails";

impl StillFixture {
    /// Sets `picky_fails` on the net where [`picky_fails`](StillFixture::picky_fails)
    /// asks for it and the oldest token of `PickyIn` is 0, and off otherwise.
    fn pick(&mut self) {
        let oldest_is_zero = self
            .net
            .tokens(self.picky_in.id())
            .next()
            .is_some_and(|(_, value)| value.downcast_ref::<u32>() == Some(&0));
        let fails = self.picky_fails && oldest_is_zero;
        if self.net.param::<bool>("picky_fails") != Some(&fails) {
            self.net.set_param("picky_fails", fails).unwrap();
            let _ = self.net.drain_events().count();
        }
    }
}

/// Runs `act`, which may meet `Picky`'s guard failing: its panic is caught
/// and handed back as `None`, and any other panic goes on.
fn unless_picky_fails<T>(act: impl FnOnce() -> T) -> Option<T> {
    match catch_unwind(AssertUnwindSafe(act)) {
        Ok(done) => Some(done),
        Err(payload) => {
            let words = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied())
                .unwrap_or_default();
            if words.contains(PICKY_FAILS) {
                None
            } else {
                std::panic::resume_unwind(payload)
            }
        }
    }
}

fn build_still_fixture(
    work_seed: &[u32],
    cadence_seed: &[u32],
    initial_subms_us: u64,
    picky_seed: &[u32],
    picky_fails: bool,
) -> (StillFixture, SystemTime) {
    let exact_start = start_time() + Duration::from_micros(initial_subms_us);
    let hand = ManualTime::new(start_time());

    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(exact_start).source(hand));
    b.exposed();

    let work = b.place::<u32>("Work");
    let cadence = b.place::<u32>("Cadence");
    let done = b.place::<u32>("Done");
    b.capacity(work, 6);
    b.seed(work, work_seed.iter().copied());
    b.seed(cadence, cadence_seed.iter().copied());

    b.param("wait", Duration::from_millis(750));
    b.param("fn_mode", 0i32);
    b.param("picky_fails", false);
    let picky_in = b.place::<u32>("PickyIn");
    b.capacity(picky_in, 4);
    b.seed(picky_in, picky_seed.iter().copied());

    // T0: Fixed Timing::after
    let t_fixed = b
        .transition(
            "FixedAfter",
            (TakeArc::new(work).named("w"),),
            (done.named("d").passing_on("w"),),
            |w: Lent<u32>| (w.pass_on(),),
        )
        .inline()
        .timing(Timing::after(Duration::from_millis(500)))
        .id();

    // T1: Parameterized Timing::after
    let t_param = b
        .transition(
            "ParamAfter",
            (TakeArc::new(work).named("w"),),
            (done.named("d").passing_on("w"),),
            |w: Lent<u32>| (w.pass_on(),),
        )
        .inline()
        .timing(Timing::after(Parameter::named("wait")))
        .id();

    // T2: Cadence Timing::every with explicit non-epoch anchor
    let anchor = start_time() + Duration::from_millis(300);
    let t_every = b
        .transition(
            "EveryGrid",
            (TakeArc::new(cadence).named("c"),),
            (done.named("d").passing_on("c"),),
            |c: Lent<u32>| (c.pass_on(),),
        )
        .inline()
        .timing(Timing::every(Duration::from_secs(2)).anchor(anchor))
        .id();

    // T3: Designer Timing::function covering normal, sub-ms, negative (clamped), None, and overflow
    let t_fn = b
        .transition(
            "FnTimed",
            (TakeArc::new(cadence).named("c"),),
            (done.named("d").passing_on("c"),),
            |c: Lent<u32>| (c.pass_on(),),
        )
        .inline()
        .timing(Timing::function(
            "custom_wait",
            ("fn_mode",),
            |start: SystemTime, mode: &i32| match *mode {
                0 => start.checked_add(Duration::from_millis(600)),
                1 => Some(start),
                2 => start.checked_sub(Duration::from_secs(5)),
                3 => None,
                4 => last_instant().checked_add(Duration::from_millis(1)),
                _ => start.checked_add(Duration::from_micros(750)),
            },
        ))
        .id();

    // T4: Timing::daily_at (start_time() is 2027-01-15T08:00:00Z, so 08:00:05 is 5s away)
    let t_daily = b
        .transition(
            "DailyAt",
            (TakeArc::new(cadence).named("c"),),
            (done.named("d").passing_on("c"),),
            |c: Lent<u32>| (c.pass_on(),),
        )
        .inline()
        .timing(Timing::daily_at("08:00:05", "+00:00"))
        .id();

    // T5: Untimed transition (initially switched off so timed waits are frequently exercised)
    let t_untimed = b
        .transition(
            "Untimed",
            (TakeArc::new(work).named("w"),),
            (done.named("d").passing_on("w"),),
            |w: Lent<u32>| (w.pass_on(),),
        )
        .inline()
        .id();

    // T6: Picky, above the rest, may fire twice at once; its guard panics
    // for any token but 0 while `picky_fails` holds.
    let t_picky = b
        .transition(
            "Picky",
            (TakeArc::new(picky_in).named("x"),),
            (done.named("d").passing_on("x"),),
            |x: Lent<u32>| (x.pass_on(),),
        )
        .inline()
        .priority(7.0)
        .auto_concurrency(2)
        .guard(Guard::function(
            "picky_guard",
            ("x", "picky_fails"),
            |x: &u32, fails: &bool| {
                assert!(!*fails || *x == 0, "{PICKY_FAILS} for {x}");
                true
            },
        ))
        .id();

    let mut net = b.build().expect("still clock net builds");
    net.check_kept_answers(true);
    net.record_events(true);
    net.switch_off(t_untimed).expect("switch_off untimed");
    let _ = net.drain_events().count();

    let mut fix = StillFixture {
        net,
        places: [work, cadence, done],
        timed: [t_fixed, t_param, t_every, t_fn, t_daily],
        untimed: t_untimed,
        picky: t_picky,
        picky_in,
        picky_fails,
        all_transitions: [t_fixed, t_param, t_every, t_fn, t_daily, t_untimed, t_picky],
    };
    fix.pick();
    (fix, exact_start)
}

/// Checks all still-clock invariants, including zero-length and backward-advance
/// probes, `due`/`enabled_since`/`next_due` consistency, and `check_kept_answers`.
fn assert_still_invariants(
    fix: &mut StillFixture,
    exact: SystemTime,
    prev_now: SystemTime,
    label: &str,
) -> Result<(), TestCaseError> {
    let now = fix.net.now();
    prop_assert!(
        is_whole_ms(now),
        "{}: now {:?} is not a whole ms",
        label,
        now
    );
    prop_assert!(
        now >= prev_now,
        "{}: clock moved backward {:?} < {:?}",
        label,
        now,
        prev_now
    );
    prop_assert_eq!(
        now,
        floor_ms(exact),
        "{}: net.now() != floor_ms(exact {:?})",
        label,
        exact
    );
    prop_assert_eq!(fix.net.clock_rate(), Some(0.0), "{}: rate drifted", label);

    // Zero-length advances ALWAYS succeed on a still clock and emit nothing, even when due <= now.
    let counts_before = fix.net.counts();
    let zero_by = fix.net.advance_by(Duration::ZERO);
    assert_ok_time(
        zero_by,
        now,
        &format!("{label}: advance_by(0) must always succeed on still clock"),
    )?;
    let zero_to = fix.net.advance_to(now);
    assert_ok_time(
        zero_to,
        now,
        &format!("{label}: advance_to(now) must always succeed on still clock"),
    )?;
    // Backward advance is ALWAYS refused cleanly without moving the clock.
    if let Some(earlier) = now.checked_sub(Duration::from_millis(1)) {
        let back = fix.net.advance_to(earlier);
        prop_assert!(
            matches!(back, Err(NetError::BeforeNow { to, now: n }) if to == earlier && n == now),
            "{}: advance_to(now - 1ms) expected BeforeNow, got {:?}",
            label,
            back
        );
    }
    prop_assert_eq!(fix.net.now(), now, "{}: probes moved clock", label);
    prop_assert_eq!(
        fix.net.counts(),
        counts_before,
        "{}: probes fired a transition",
        label
    );
    prop_assert_eq!(
        fix.net.drain_events().count(),
        0,
        "{}: probes emitted events",
        label
    );

    let status = fix.net.transition_status(fix.untimed).unwrap();
    // Check untimed transition reports no timing state.
    prop_assert_eq!(status.enabled_since, None);
    prop_assert_eq!(status.due, None);
    prop_assert!(!status.timing_failed);

    // Trigger full kept-answer + readiness verification.
    let firable_res = fix.net.firable();
    let enabled: BTreeSet<TransitionId> = fix.net.enabled().into_iter().collect();
    let statuses = fix.net.transition_statuses();
    for &t in &fix.all_transitions {
        let alone = fix.net.transition_status(t);
        prop_assert_eq!(
            alone.as_ref(),
            statuses.get(t.index() as usize),
            "{}: the status of one transition is its entry in the listing",
            label
        );
    }
    let next_due = fix.net.next_due();

    // Check timed transitions: enabled_since, due, timing_failed, firable, and next_due agreement.
    let mut min_due: Option<SystemTime> = None;
    let mut any_waiting_later = false;
    let mut any_timing_failed = false;
    let mut due_timed: BTreeSet<TransitionId> = BTreeSet::new();
    for &t in &fix.timed {
        let status = fix.net.transition_status(t).unwrap();
        let since = status.enabled_since;
        let due = status.due;
        let failed = status.timing_failed;
        if enabled.contains(&t) {
            let s = since.expect("enabled timed transition must have enabled_since");
            prop_assert!(is_whole_ms(s), "{}: enabled_since not whole ms", label);
            if failed {
                any_timing_failed = true;
                prop_assert_eq!(due, None, "{}: failed timing must have due == None", label);
            } else {
                let d = due.expect("non-failed enabled timed transition must have due");
                prop_assert!(is_whole_ms(d), "{}: due not whole ms", label);
                prop_assert!(d >= s, "{}: due {:?} < enabled_since {:?}", label, d, s);
                min_due = Some(min_due.map_or(d, |m| m.min(d)));
                if d <= now {
                    due_timed.insert(t);
                } else {
                    any_waiting_later = true;
                }
            }
        } else {
            prop_assert_eq!(
                since,
                None,
                "{}: disabled timed transition has enabled_since",
                label
            );
            prop_assert_eq!(due, None, "{}: disabled timed transition has due", label);
            prop_assert!(
                !failed,
                "{}: disabled timed transition has timing_failed",
                label
            );
        }
    }

    // When any enabled transition's timing failed, firable() returns Err(SelectionFailed);
    // otherwise it returns Ok and agrees with due <= now and readiness.until expiration.
    if any_timing_failed {
        prop_assert!(
            firable_res.is_err(),
            "{}: expected firable() Err when a timing failed, got {:?}",
            label,
            firable_res
        );
        // A net whose choice cannot be made does not report waiting (a step meets the error).
        prop_assert_eq!(
            fix.net.waiting(),
            None,
            "{}: failed timing must not report waiting",
            label
        );
    } else {
        let firable: BTreeSet<TransitionId> = firable_res
            .expect("firable succeeds when no timing failed")
            .into_iter()
            .collect();
        // Picky, firable as the choice sees it, holds every timed transition
        // back, its priority above theirs.
        let picky_first = firable.contains(&fix.picky);
        for &t in &fix.timed {
            if due_timed.contains(&t) && !picky_first {
                prop_assert!(
                    firable.contains(&t),
                    "{}: due timed transition {:?} not in firable (stale readiness.until?)",
                    label,
                    t
                );
            } else {
                prop_assert!(
                    !firable.contains(&t),
                    "{}: non-due timed transition {:?} should not be firable",
                    label,
                    t
                );
            }
        }

        // Waiting reason must agree with firable & timed-not-yet-due.
        let waiting = fix.net.waiting();
        if firable.is_empty() && any_waiting_later {
            prop_assert!(
                matches!(&waiting, Some(Waiting::Clock(clock))
                    if clock.what == DueKind::Fire && fix.timed.contains(&clock.transition)),
                "{}: expected the clock and the timed transition first due when only \
                 future timed transitions enabled, got {:?}",
                label,
                waiting
            );
        } else if !firable.is_empty() {
            prop_assert_eq!(
                waiting,
                None,
                "{}: net with firable transitions should not report waiting",
                label
            );
        }
    }

    // In this net (no rechecks, no in-flight deadlines/tries), next_due MUST equal min_due.
    prop_assert_eq!(
        next_due,
        min_due,
        "{}: next_due() != min over timed transitions",
        label
    );

    // On a still clock, recheck_in() is always None when something is due in the future,
    // and Some(ZERO) if already due? Wait: recheck_in uses real_time_until on readiness.until
    // which only tracks future dues (> now), so on rate == 0.0 it is ALWAYS None!
    prop_assert_eq!(
        fix.net.recheck_in(),
        None,
        "{}: still clock recheck_in() must be None",
        label
    );

    Ok(())
}

proptest! {
    #![proptest_config(config(48))]

    #[test]
    fn still_clock_advance_and_timing_laws(
        work_seed in proptest::collection::vec(1u32..20, 1..=3),
        cadence_seed in proptest::collection::vec(1u32..20, 1..=2),
        initial_subms_us in prop_oneof![Just(0u64), Just(500), Just(999)],
        picky_seed in proptest::collection::vec(0u32..3, 0..=3),
        picky_fails in any::<bool>(),
        ops in proptest::collection::vec(arb_still_op(), 20..=50),
    ) {
        let (mut fix, mut exact) = build_still_fixture(
            &work_seed,
            &cadence_seed,
            initial_subms_us,
            &picky_seed,
            picky_fails,
        );
        let mut prev_now = fix.net.now();
        assert_still_invariants(&mut fix, exact, prev_now, "still init")?;

        for (step_idx, op) in ops.into_iter().enumerate() {
            let label = format!("still step {step_idx} ({op:?})");
            let now_before = fix.net.now();
            let due_before = fix.net.next_due();
            let counts_before = fix.net.counts();

            match op {
                StillOp::Advance => {
                    let res = fix.net.advance();
                    prop_assert_eq!(
                        fix.net.counts(),
                        counts_before,
                        "{}: advance() fired transitions",
                        label
                    );
                    prop_assert_eq!(
                        fix.net.drain_events().count(),
                        0,
                        "{}: advance() emitted events",
                        label
                    );
                    match due_before {
                        None => {
                            prop_assert!(
                                matches!(res, Err(NetError::NothingDue)),
                                "{}: expected NothingDue, got {:?}",
                                label,
                                res
                            );
                        }
                        Some(d) if d <= now_before => {
                            prop_assert!(
                                matches!(res, Err(NetError::DueFirst(ref df)) if df.due == d),
                                "{}: expected DueFirst({:?}), got {:?}",
                                label,
                                d,
                                res
                            );
                        }
                        Some(d) => {
                            assert_ok_time(res, d, &format!("{label}: advance()"))?;
                            exact = exact.max(d);
                        }
                    }
                }
                StillOp::AdvanceBy(kind) => {
                    let delta = match kind {
                        StillAdvanceBy::Zero => Duration::ZERO,
                        StillAdvanceBy::SubMs(us) => Duration::from_micros(us),
                        StillAdvanceBy::ExactToDue => due_before
                            .and_then(|d| d.duration_since(exact).ok())
                            .unwrap_or(Duration::from_millis(10)),
                        StillAdvanceBy::HalfToDue => due_before
                            .and_then(|d| d.duration_since(exact).ok())
                            .map(|gap| gap / 2)
                            .unwrap_or(Duration::from_millis(5)),
                        StillAdvanceBy::JustBeforeDueUs(us) => due_before
                            .and_then(|d| d.duration_since(exact).ok())
                            .and_then(|gap| gap.checked_sub(Duration::from_micros(us)))
                            .unwrap_or(Duration::from_micros(500)),
                        StillAdvanceBy::JustPastDueUs(us) => due_before
                            .and_then(|d| d.duration_since(exact).ok())
                            .map(|gap| gap + Duration::from_micros(us))
                            .unwrap_or(Duration::from_micros(us)),
                        StillAdvanceBy::FixedMs(ms) => Duration::from_millis(ms),
                        StillAdvanceBy::OverflowMax => Duration::MAX,
                    };

                    let res = fix.net.advance_by(delta);
                    prop_assert_eq!(
                        fix.net.counts(),
                        counts_before,
                        "{}: advance_by({:?}) fired transitions",
                        label,
                        delta
                    );
                    prop_assert_eq!(
                        fix.net.drain_events().count(),
                        0,
                        "{}: advance_by({:?}) emitted events",
                        label,
                        delta
                    );

                    match exact.checked_add(delta) {
                        None => {
                            prop_assert!(
                                matches!(res, Err(NetError::PastLastInstant { .. })),
                                "{}: overflow advance_by expected PastLastInstant, got {:?}",
                                label,
                                res
                            );
                        }
                        Some(target) if target > last_instant() => {
                            prop_assert!(
                                matches!(res, Err(NetError::PastLastInstant { .. })),
                                "{}: past-last advance_by expected PastLastInstant, got {:?}",
                                label,
                                res
                            );
                        }
                        Some(target) if target == exact => {
                            assert_ok_time(
                                res,
                                now_before,
                                &format!("{label}: zero advance_by must always succeed"),
                            )?;
                        }
                        Some(target) => {
                            if let Some(d) = due_before
                                && (d <= now_before || target > d)
                            {
                                prop_assert!(
                                    matches!(res, Err(NetError::DueFirst(ref df)) if df.due == d),
                                    "{}: advance_by({:?}) target {:?} vs due {:?} expected DueFirst, got {:?}",
                                    label,
                                    delta,
                                    target,
                                    d,
                                    res
                                );
                            } else {
                                assert_ok_time(
                                    res,
                                    floor_ms(target),
                                    &format!("{label}: advance_by({delta:?})"),
                                )?;
                                exact = target;
                            }
                        }
                    }
                }
                StillOp::AdvanceTo(kind) => {
                    let to = match kind {
                        StillAdvanceTo::Now => now_before,
                        StillAdvanceTo::BeforeNowMs(ms) => now_before
                            .checked_sub(Duration::from_millis(ms))
                            .unwrap_or(SystemTime::UNIX_EPOCH),
                        StillAdvanceTo::BeforeNowUs(us) => now_before
                            .checked_sub(Duration::from_micros(us))
                            .unwrap_or(SystemTime::UNIX_EPOCH),
                        StillAdvanceTo::ExactDue => {
                            due_before.unwrap_or(now_before + Duration::from_millis(10))
                        }
                        StillAdvanceTo::MidToDue => due_before
                            .and_then(|d| d.duration_since(now_before).ok())
                            .map(|gap| now_before + gap / 2)
                            .unwrap_or(now_before + Duration::from_millis(5)),
                        StillAdvanceTo::PastDueNanos(ns) => {
                            due_before.unwrap_or(now_before) + Duration::from_nanos(ns)
                        }
                        StillAdvanceTo::PastDueUs(us) => {
                            due_before.unwrap_or(now_before) + Duration::from_micros(us)
                        }
                        StillAdvanceTo::PastDueMs(ms) => {
                            due_before.unwrap_or(now_before) + Duration::from_millis(ms)
                        }
                        StillAdvanceTo::PastLastInstant => {
                            last_instant() + Duration::from_millis(1)
                        }
                    };

                    let res = fix.net.advance_to(to);
                    prop_assert_eq!(
                        fix.net.counts(),
                        counts_before,
                        "{}: advance_to({:?}) fired transitions",
                        label,
                        to
                    );
                    prop_assert_eq!(
                        fix.net.drain_events().count(),
                        0,
                        "{}: advance_to({:?}) emitted events",
                        label,
                        to
                    );

                    if to < now_before {
                        prop_assert!(
                            matches!(res, Err(NetError::BeforeNow { to: t, now: n }) if t == to && n == now_before),
                            "{}: advance_to({:?}) < now {:?} expected BeforeNow, got {:?}",
                            label,
                            to,
                            now_before,
                            res
                        );
                    } else {
                        let target = exact.max(to);
                        if target > last_instant() {
                            prop_assert!(
                                matches!(res, Err(NetError::PastLastInstant { .. })),
                                "{}: advance_to past last_instant expected PastLastInstant, got {:?}",
                                label,
                                res
                            );
                        } else if target == exact {
                            assert_ok_time(
                                res,
                                now_before,
                                &format!("{label}: advance_to({to:?}) <= exact {exact:?}"),
                            )?;
                        } else if let Some(d) = due_before
                            && (d <= now_before || target > d)
                        {
                            prop_assert!(
                                matches!(res, Err(NetError::DueFirst(ref df)) if df.due == d),
                                "{}: advance_to({:?}) target {:?} vs due {:?} expected DueFirst, got {:?}",
                                label,
                                to,
                                target,
                                d,
                                res
                            );
                        } else {
                            assert_ok_time(
                                res,
                                floor_ms(target),
                                &format!("{label}: advance_to({to:?})"),
                            )?;
                            exact = target;
                        }
                    }
                }
                StillOp::SetWaitParam(choice) => {
                    let dur = match choice {
                        WaitParam::Zero => Duration::ZERO,
                        WaitParam::Ms(ms) => Duration::from_millis(ms),
                        WaitParam::SubMsUs(us) => Duration::from_micros(us),
                        WaitParam::OverflowMax => Duration::MAX,
                    };
                    let t_param = fix.timed[1];
                    let since_before = fix.net.transition_status(t_param).unwrap().enabled_since;
                    fix.net.set_param("wait", dur).unwrap();
                    // Rule 12: changing a parameter reworks due from the SAME start.
                    prop_assert_eq!(
                        fix.net.transition_status(t_param).unwrap().enabled_since,
                        since_before,
                        "{}: set_param must keep enabled_since",
                        label
                    );
                    if let Some(start) = since_before {
                        match start.checked_add(dur).map(ceil_ms).filter(|d| *d <= last_instant()) {
                            Some(expected_due) => {
                                let status = fix.net.transition_status(t_param).unwrap();
                                prop_assert_eq!(status.due, Some(expected_due));
                                prop_assert!(!status.timing_failed);
                            }
                            None => {
                                let status = fix.net.transition_status(t_param).unwrap();
                                prop_assert_eq!(status.due, None);
                                prop_assert!(status.timing_failed);
                            }
                        }
                    }
                    let _ = fix.net.drain_events().count();
                }
                StillOp::SetFnMode(mode) => {
                    let t_fn = fix.timed[3];
                    let since_before = fix.net.transition_status(t_fn).unwrap().enabled_since;
                    fix.net.set_param("fn_mode", mode).unwrap();
                    prop_assert_eq!(fix.net.transition_status(t_fn).unwrap().enabled_since, since_before);
                    if let Some(start) = since_before {
                        match mode {
                            2 => {
                                let status = fix.net.transition_status(t_fn).unwrap();
                                // Negative answer clamps up to start.
                                prop_assert_eq!(status.due, Some(start));
                                prop_assert!(!status.timing_failed);
                            }
                            3 | 4 => {
                                let status = fix.net.transition_status(t_fn).unwrap();
                                // None or past last_instant fails timing.
                                prop_assert_eq!(status.due, None);
                                prop_assert!(status.timing_failed);
                            }
                            5 => {
                                // +750us rounds UP to +1ms.
                                prop_assert_eq!(
                                    fix.net.transition_status(t_fn).unwrap().due,
                                    Some(start + Duration::from_millis(1))
                                );
                            }
                            _ => {}
                        }
                    }
                    let _ = fix.net.drain_events().count();
                }
                StillOp::FireNamed(idx) => {
                    let t = fix.all_transitions[idx % fix.all_transitions.len()];
                    let due_t = fix.net.transition_status(t).unwrap().due;
                    let any_timing_failed = fix.timed.iter().any(|&ti| fix.net.transition_status(ti).unwrap().timing_failed);
                    let Some(res) = unless_picky_fails(|| fix.net.fire(t)) else {
                        prop_assert_eq!(fix.net.counts(), counts_before, "{}: Picky's failure fired nothing", label);
                        let _ = fix.net.drain_events().count();
                        fix.pick();
                        assert_still_invariants(&mut fix, exact, prev_now, &label)?;
                        prev_now = fix.net.now();
                        continue;
                    };
                    if let Some(d) = due_t
                        && d > now_before
                    {
                        if any_timing_failed {
                            prop_assert!(
                                matches!(res, Err(NetError::SelectionFailed(_))),
                                "{}: firing {:?} while another timing failed must return SelectionFailed, got {:?}",
                                label,
                                t,
                                res
                            );
                        } else {
                            prop_assert!(
                                matches!(res, Err(NetError::NotDue(ref nd)) if nd.due == d && nd.transition == t),
                                "{}: firing {:?} before due {:?} (now {:?}) must return NotDue, got {:?}",
                                label,
                                t,
                                d,
                                now_before,
                                res
                            );
                        }
                    }
                    for ev in fix.net.drain_events() {
                        if let Event::Launched {
                            transition,
                            launched_at,
                            due_at,
                            ..
                        } = ev
                        {
                            prop_assert_eq!(launched_at, now_before);
                            if fix.timed.contains(&transition) {
                                let d = due_at.expect("timed launch must carry due_at");
                                prop_assert!(
                                    d <= launched_at,
                                    "{}: launched early: due {:?} > launched_at {:?}",
                                    label,
                                    d,
                                    launched_at
                                );
                            } else {
                                prop_assert_eq!(due_at, None);
                            }
                        }
                    }
                }
                StillOp::FireUnnamed => {
                    if unless_picky_fails(|| fix.net.fire(None)).is_none() {
                        prop_assert_eq!(fix.net.counts(), counts_before, "{}: Picky's failure fired nothing", label);
                    }
                    for ev in fix.net.drain_events() {
                        if let Event::Launched {
                            transition,
                            launched_at,
                            due_at,
                            ..
                        } = ev
                        {
                            prop_assert_eq!(launched_at, now_before);
                            if fix.timed.contains(&transition) {
                                let d = due_at.expect("timed launch must carry due_at");
                                prop_assert!(d <= launched_at);
                            } else {
                                prop_assert_eq!(due_at, None);
                            }
                        }
                    }
                }
                StillOp::Step => {
                    // What a step that meets Picky's failure launched before
                    // it lands as the net catches up.
                    if unless_picky_fails(|| fix.net.step()).is_none() {
                        let _ = fix.net.catch_up();
                    }
                    for ev in fix.net.drain_events() {
                        if let Event::Launched {
                            transition,
                            launched_at,
                            due_at,
                            ..
                        } = ev
                        {
                            prop_assert_eq!(launched_at, now_before);
                            if fix.timed.contains(&transition) {
                                let d = due_at.expect("timed launch must carry due_at");
                                prop_assert!(d <= launched_at);
                            }
                        }
                    }
                }
                StillOp::CatchUp => {
                    let ended = fix.net.catch_up();
                    prop_assert!(ended.is_empty(), "{}: all transitions are inline", label);
                    let _ = fix.net.drain_events().count();
                }
                StillOp::TryPut { place, val } => {
                    let p = fix.places[place % 2];
                    let _ = fix.net.try_put(p, val);
                    let _ = fix.net.drain_events().count();
                }
                StillOp::Remove { place, slot } => {
                    let p = fix.places[place % 2];
                    let toks: Vec<TokenId> = fix.net.tokens(p.id()).map(|(id, _)| id).collect();
                    if !toks.is_empty() {
                        let _ = fix.net.remove(p.id(), toks[slot % toks.len()]);
                    }
                    let _ = fix.net.drain_events().count();
                }
                StillOp::SwitchToggle { trans, on } => {
                    let t = fix.all_transitions[trans % fix.all_transitions.len()];
                    if on {
                        fix.net.switch_on(t).unwrap();
                    } else {
                        fix.net.switch_off(t).unwrap();
                    }
                    let _ = fix.net.drain_events().count();
                }
                StillOp::PickyPut(val) => {
                    let _ = fix.net.try_put(fix.picky_in, val);
                    let _ = fix.net.drain_events().count();
                }
                StillOp::PickyFails(fails) => fix.picky_fails = fails,
            }

            fix.pick();
            assert_still_invariants(&mut fix, exact, prev_now, &label)?;
            prev_now = fix.net.now();
        }
    }
}

// =============================================================================
// Suite 2: External-state recheck & kept-answer expiry (`until: Some(t)`)
// =============================================================================

#[derive(Debug, Clone, Copy)]
enum RecheckOp {
    ToggleLook(bool),
    TogglePeek(bool),
    Advance,
    AdvanceByZero,
    AdvanceBySubMs(u64),
    AdvanceByMs(u64),
    AdvanceToDue,
    AdvancePastDueUs(u64),
    FireUnnamed,
    FireNamed(usize),
    Step,
    ReadEnabled,
    ReadFirable,
    SetDelayMs(u64),
    SwitchToggle { trans: usize, on: bool },
    TryPut(u32),
    Remove(usize),
}

fn arb_recheck_op() -> impl Strategy<Value = RecheckOp> {
    prop_oneof![
        3 => any::<bool>().prop_map(RecheckOp::ToggleLook),
        3 => any::<bool>().prop_map(RecheckOp::TogglePeek),
        6 => Just(RecheckOp::Advance),
        2 => Just(RecheckOp::AdvanceByZero),
        3 => prop_oneof![Just(250u64), Just(500)].prop_map(RecheckOp::AdvanceBySubMs),
        4 => prop_oneof![Just(100u64), Just(500), Just(1_000)].prop_map(RecheckOp::AdvanceByMs),
        4 => Just(RecheckOp::AdvanceToDue),
        3 => prop_oneof![Just(1u64), Just(500)].prop_map(RecheckOp::AdvancePastDueUs),
        5 => Just(RecheckOp::FireUnnamed),
        4 => (0usize..3).prop_map(RecheckOp::FireNamed),
        3 => Just(RecheckOp::Step),
        3 => Just(RecheckOp::ReadEnabled),
        3 => Just(RecheckOp::ReadFirable),
        3 => prop_oneof![Just(0u64), Just(300), Just(1_200)].prop_map(RecheckOp::SetDelayMs),
        3 => (0usize..3, any::<bool>()).prop_map(|(trans, on)| RecheckOp::SwitchToggle { trans, on }),
        3 => (1u32..50).prop_map(RecheckOp::TryPut),
        2 => (0usize..6).prop_map(RecheckOp::Remove),
    ]
}

proptest! {
    #![proptest_config(config(48))]

    #[test]
    fn still_clock_recheck_and_kept_answer_expiry(
        seed in proptest::collection::vec(1u32..20, 1..=3),
        ops in proptest::collection::vec(arb_recheck_op(), 20..=50),
    ) {
        let look_open = Arc::new(AtomicBool::new(false));
        let peek_open = Arc::new(AtomicBool::new(false));
        let look_asks = Arc::new(AtomicUsize::new(0));
        let peek_asks = Arc::new(AtomicUsize::new(0));

        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(start_time()));
        b.exposed();
        b.param("delay", Duration::from_millis(600));
        let lamp = b.place::<u32>("Lamp");
        let done = b.place::<u32>("Done");
        b.capacity(lamp, 6);
        b.seed(lamp, seed.iter().copied());

        // T0: Look — external state, recheck_every 500ms
        let l_open = Arc::clone(&look_open);
        let l_asks = Arc::clone(&look_asks);
        let t_look = b
            .transition(
                "Look",
                (TakeArc::new(lamp).named("lamp"),),
                (done.named("done").passing_on("lamp"),),
                |lamp: Lent<u32>| (lamp.pass_on(),),
            )
            .inline()
            .guard(Guard::function("look_open", ("lamp",), move |_: &u32| {
                l_asks.fetch_add(1, Ordering::SeqCst);
                l_open.load(Ordering::SeqCst)
            }))
            .reads_external_state(ExternalState::new().recheck_every(Duration::from_millis(500)))
            .id();

        // T1: Peek — external state, sub-ms recheck_every 750.5ms (rounds UP to 751ms!)
        let p_open = Arc::clone(&peek_open);
        let p_asks = Arc::clone(&peek_asks);
        let t_peek = b
            .transition(
                "Peek",
                (TakeArc::new(lamp).named("lamp"),),
                (done.named("done").passing_on("lamp"),),
                |lamp: Lent<u32>| (lamp.pass_on(),),
            )
            .inline()
            .guard(Guard::function("peek_open", ("lamp",), move |_: &u32| {
                p_asks.fetch_add(1, Ordering::SeqCst);
                p_open.load(Ordering::SeqCst)
            }))
            .reads_external_state(ExternalState::new().recheck_every(Duration::from_micros(750_500)))
            .id();

        // T2: Timed — parameterized Timing::after
        let t_timed = b
            .transition(
                "Timed",
                (TakeArc::new(lamp).named("lamp"),),
                (done.named("done").passing_on("lamp"),),
                |lamp: Lent<u32>| (lamp.pass_on(),),
            )
            .inline()
            .timing(Timing::after(Parameter::named("delay")))
            .id();

        let transitions = [t_look, t_peek, t_timed];
        let mut net = b.build().expect("recheck net builds");
        net.check_kept_answers(true);
        net.record_events(true);

        let mut exact = start_time();
        let mut prev_now = net.now();
        let mut look_switched_on = true;
        let mut peek_switched_on = true;

        for (step_idx, op) in ops.into_iter().enumerate() {
            let label = format!("recheck step {step_idx} ({op:?})");
            let now_before = net.now();
            let due_before = net.next_due();
            let counts_before = net.counts();
            let look_asks_before = look_asks.load(Ordering::SeqCst);
            let peek_asks_before = peek_asks.load(Ordering::SeqCst);

            match op {
                RecheckOp::ToggleLook(open) => {
                    look_open.store(open, Ordering::SeqCst);
                }
                RecheckOp::TogglePeek(open) => {
                    peek_open.store(open, Ordering::SeqCst);
                }
                RecheckOp::Advance => {
                    let res = net.advance();
                    prop_assert_eq!(net.counts(), counts_before);
                    prop_assert_eq!(net.drain_events().count(), 0);
                    // Advancing must NEVER ask external-state guards.
                    prop_assert_eq!(look_asks.load(Ordering::SeqCst), look_asks_before);
                    prop_assert_eq!(peek_asks.load(Ordering::SeqCst), peek_asks_before);
                    match due_before {
                        None => prop_assert!(matches!(res, Err(NetError::NothingDue))),
                        Some(d) if d <= now_before => {
                            prop_assert!(
                                matches!(res, Err(NetError::DueFirst(ref df)) if df.due == d),
                                "{}: expected DueFirst({:?}), got {:?}",
                                label,
                                d,
                                res
                            );
                        }
                        Some(d) => {
                            assert_ok_time(res, d, &format!("{label}: advance"))?;
                            exact = exact.max(d);
                        }
                    }
                }
                RecheckOp::AdvanceByZero => {
                    assert_ok_time(
                        net.advance_by(Duration::ZERO),
                        now_before,
                        &format!("{label}: advance_by(0)"),
                    )?;
                    assert_ok_time(
                        net.advance_to(now_before),
                        now_before,
                        &format!("{label}: advance_to(now)"),
                    )?;
                    prop_assert_eq!(net.counts(), counts_before);
                    prop_assert_eq!(look_asks.load(Ordering::SeqCst), look_asks_before);
                }
                RecheckOp::AdvanceBySubMs(us) => {
                    let delta = Duration::from_micros(us);
                    let target = exact + delta;
                    let res = net.advance_by(delta);
                    prop_assert_eq!(net.counts(), counts_before);
                    prop_assert_eq!(look_asks.load(Ordering::SeqCst), look_asks_before);
                    if let Some(d) = due_before
                        && (d <= now_before || target > d)
                    {
                        prop_assert!(
                            matches!(res, Err(NetError::DueFirst(ref df)) if df.due == d),
                            "{}: sub-ms advance expected DueFirst({:?}), got {:?}",
                            label,
                            d,
                            res
                        );
                    } else {
                        assert_ok_time(res, floor_ms(target), &format!("{label}: sub-ms advance"))?;
                        exact = target;
                    }
                }
                RecheckOp::AdvanceByMs(ms) => {
                    let delta = Duration::from_millis(ms);
                    let target = exact + delta;
                    let res = net.advance_by(delta);
                    prop_assert_eq!(net.counts(), counts_before);
                    prop_assert_eq!(look_asks.load(Ordering::SeqCst), look_asks_before);
                    if let Some(d) = due_before
                        && (d <= now_before || target > d)
                    {
                        prop_assert!(
                            matches!(res, Err(NetError::DueFirst(ref df)) if df.due == d),
                            "{}: ms advance expected DueFirst({:?}), got {:?}",
                            label,
                            d,
                            res
                        );
                    } else {
                        assert_ok_time(res, floor_ms(target), &format!("{label}: ms advance"))?;
                        exact = target;
                    }
                }
                RecheckOp::AdvanceToDue => {
                    if let Some(d) = due_before {
                        let res = net.advance_to(d);
                        prop_assert_eq!(net.counts(), counts_before);
                        prop_assert_eq!(look_asks.load(Ordering::SeqCst), look_asks_before);
                        if d < now_before {
                            prop_assert!(
                                matches!(res, Err(NetError::BeforeNow { .. })),
                                "{}: expected BeforeNow, got {:?}",
                                label,
                                res
                            );
                        } else if d == now_before {
                            assert_ok_time(res, now_before, &format!("{label}: advance_to(due==now)"))?;
                        } else {
                            assert_ok_time(res, d, &format!("{label}: advance_to(due)"))?;
                            exact = exact.max(d);
                        }
                    }
                }
                RecheckOp::AdvancePastDueUs(us) => {
                    if let Some(d) = due_before {
                        let to = d + Duration::from_micros(us);
                        let res = net.advance_to(to);
                        prop_assert_eq!(net.counts(), counts_before);
                        if to < now_before {
                            prop_assert!(
                                matches!(res, Err(NetError::BeforeNow { .. })),
                                "{}: expected BeforeNow, got {:?}",
                                label,
                                res
                            );
                        } else if to <= exact {
                            assert_ok_time(res, now_before, &format!("{label}: advance_to <= exact"))?;
                        } else {
                            prop_assert!(
                                matches!(res, Err(NetError::DueFirst(ref df)) if df.due == d),
                                "{}: advance_to({:?}) past due {:?} expected DueFirst, got {:?}",
                                label,
                                to,
                                d,
                                res
                            );
                        }
                    }
                }
                RecheckOp::FireUnnamed => {
                    let had_lamp = net.count(lamp.id()) > 0;
                    let _ = net.fire(None);
                    let _ = net.drain_events().count();
                    // If Look is switched on, has tokens, and nothing fired ahead of it,
                    // Look was asked and its recheck is now >= now + 500ms (or it fired).
                    if look_switched_on && had_lamp && net.counts() == counts_before {
                        prop_assert!(
                            look_asks.load(Ordering::SeqCst) > look_asks_before,
                            "{}: FireUnnamed with no launch must ask Look",
                            label
                        );
                        let nd = net.next_due().expect("Look recheck must be due");
                        prop_assert!(
                            nd <= now_before + Duration::from_millis(500),
                            "{}: next_due {:?} > now + 500ms",
                            label,
                            nd
                        );
                    }
                    if peek_switched_on && had_lamp && net.counts() == counts_before {
                        prop_assert!(
                            peek_asks.load(Ordering::SeqCst) > peek_asks_before,
                            "{}: FireUnnamed with no launch must ask Peek",
                            label
                        );
                    }
                }
                RecheckOp::FireNamed(idx) => {
                    let t = transitions[idx % transitions.len()];
                    let _ = net.fire(t);
                    let _ = net.drain_events().count();
                }
                RecheckOp::Step => {
                    let _ = net.step();
                    let _ = net.drain_events().count();
                }
                RecheckOp::ReadEnabled => {
                    let had_lamp = net.count(lamp.id()) > 0;
                    let enabled = net.enabled();
                    if look_switched_on && had_lamp {
                        prop_assert!(
                            look_asks.load(Ordering::SeqCst) > look_asks_before,
                            "{}: enabled() must re-ask Look",
                            label
                        );
                        prop_assert_eq!(
                            enabled.contains(&t_look),
                            look_open.load(Ordering::SeqCst),
                            "{}: enabled(Look) disagrees with external bool",
                            label
                        );
                    }
                    if peek_switched_on && had_lamp {
                        prop_assert!(
                            peek_asks.load(Ordering::SeqCst) > peek_asks_before,
                            "{}: enabled() must re-ask Peek",
                            label
                        );
                        prop_assert_eq!(
                            enabled.contains(&t_peek),
                            peek_open.load(Ordering::SeqCst),
                            "{}: enabled(Peek) disagrees with external bool",
                            label
                        );
                        // Peek's 750.5ms recheck must round up to whole ms (751ms).
                        if let Some(nd) = net.next_due() {
                            prop_assert!(is_whole_ms(nd));
                        }
                    }
                }
                RecheckOp::ReadFirable => {
                    let had_lamp = net.count(lamp.id()) > 0;
                    let firable = net.firable().unwrap();
                    if look_switched_on && had_lamp {
                        prop_assert_eq!(
                            firable.contains(&t_look),
                            look_open.load(Ordering::SeqCst),
                            "{}: firable(Look) disagrees with external bool",
                            label
                        );
                    }
                    // Also check: a recheck alone NEVER makes a net wait for the clock (rule 19/20).
                    let timed_later = net.transition_status(t_timed).unwrap().due.is_some_and(|d| d > net.now());
                    if firable.is_empty() && !timed_later {
                        let waiting = net.waiting();
                        prop_assert!(
                            !matches!(waiting, Some(Waiting::Clock(_))),
                            "{}: recheck alone must not report the clock, got {:?}",
                            label,
                            waiting
                        );
                    }
                }
                RecheckOp::SetDelayMs(ms) => {
                    net.set_param("delay", Duration::from_millis(ms)).unwrap();
                    let _ = net.drain_events().count();
                }
                RecheckOp::SwitchToggle { trans, on } => {
                    let idx = trans % transitions.len();
                    let t = transitions[idx];
                    if on {
                        net.switch_on(t).unwrap();
                    } else {
                        net.switch_off(t).unwrap();
                    }
                    if idx == 0 {
                        look_switched_on = on;
                    } else if idx == 1 {
                        peek_switched_on = on;
                    }
                    let _ = net.drain_events().count();
                }
                RecheckOp::TryPut(val) => {
                    let _ = net.try_put(lamp, val);
                    let _ = net.drain_events().count();
                }
                RecheckOp::Remove(slot) => {
                    let toks: Vec<TokenId> = net.tokens(lamp.id()).map(|(id, _)| id).collect();
                    if !toks.is_empty() {
                        let _ = net.remove(lamp.id(), toks[slot % toks.len()]);
                    }
                    let _ = net.drain_events().count();
                }
            }

            let now = net.now();
            prop_assert!(is_whole_ms(now));
            prop_assert!(now >= prev_now);
            prop_assert_eq!(now, floor_ms(exact));
            // Zero-length advance ALWAYS succeeds without re-asking external guards.
            let asks_now = look_asks.load(Ordering::SeqCst);
            assert_ok_time(
                net.advance_by(Duration::ZERO),
                now,
                &format!("{label}: post-step advance_by(0)"),
            )?;
            assert_ok_time(
                net.advance_to(now),
                now,
                &format!("{label}: post-step advance_to(now)"),
            )?;
            prop_assert_eq!(look_asks.load(Ordering::SeqCst), asks_now);
            prev_now = now;
        }
    }
}

// =============================================================================
// Suite 3: Moving clock (`rate > 0`), rate changes, and sub-ms precision
// =============================================================================

/// Exact shadow of `clock::Reading` for a simulated clock driven by `ManualTime`.
#[derive(Debug, Clone)]
struct ShadowClock {
    rate: f64,
    at: SystemTime,
    since: Duration,
    told: Option<SystemTime>,
}

impl ShadowClock {
    fn new(start: SystemTime, rate: f64, elapsed: Duration) -> Self {
        Self {
            rate: rate + 0.0,
            at: start,
            since: elapsed,
            told: None,
        }
    }

    fn exact(&self, elapsed: Duration) -> SystemTime {
        let passed = elapsed.saturating_sub(self.since);
        let run = if self.rate == 0.0 {
            Duration::ZERO
        } else if self.rate == 1.0 {
            passed
        } else {
            nanos_f64((passed.as_nanos() as f64 * self.rate).round())
        };
        self.at
            .checked_add(run)
            .unwrap_or_else(last_instant)
            .min(last_instant())
    }

    fn tell(&mut self, exact: SystemTime) -> SystemTime {
        let reading = floor_ms(exact);
        let told = self.told.map_or(reading, |prev| prev.max(reading));
        self.told = Some(told);
        told
    }

    fn now(&mut self, elapsed: Duration) -> SystemTime {
        let exact = self.exact(elapsed);
        self.tell(exact)
    }

    fn set(&mut self, rate: f64, exact: SystemTime, elapsed: Duration) {
        self.rate = rate + 0.0;
        self.at = exact;
        self.since = elapsed;
    }
}

#[derive(Debug, Clone, Copy)]
enum RateChoice {
    Zero,
    Quarter,
    Half,
    ThreeQuarters,
    One,
    TwoHalf,
    Ten,
    InvalidNeg,
    InvalidNan,
    InvalidInf,
}

impl RateChoice {
    fn as_f64(self) -> f64 {
        match self {
            RateChoice::Zero => 0.0,
            RateChoice::Quarter => 0.25,
            RateChoice::Half => 0.5,
            RateChoice::ThreeQuarters => 0.75,
            RateChoice::One => 1.0,
            RateChoice::TwoHalf => 2.5,
            RateChoice::Ten => 10.0,
            RateChoice::InvalidNeg => -0.5,
            RateChoice::InvalidNan => f64::NAN,
            RateChoice::InvalidInf => f64::INFINITY,
        }
    }

    fn is_valid(self) -> bool {
        let r = self.as_f64();
        r.is_finite() && r >= 0.0
    }
}

#[derive(Debug, Clone, Copy)]
enum MovingOp {
    MoveRealTimeUs(u64),
    SetRate(RateChoice),
    Advance,
    AdvanceByUs(u64),
    AdvanceByPastDueMs(u64),
    AdvanceByOverflow,
    AdvanceToNow,
    AdvanceToBeforeNowMs(u64),
    AdvanceToDue,
    AdvanceToPastDueMs(u64),
    AdvanceToPastLast,
    FireNamed(usize),
    FireUnnamed,
    Step,
    CatchUp,
    SetDelayMs(u64),
    TryPut(u32),
    Remove(usize),
    SwitchToggle { trans: usize, on: bool },
}

fn arb_rate_choice() -> impl Strategy<Value = RateChoice> {
    prop_oneof![
        3 => Just(RateChoice::Zero),
        2 => Just(RateChoice::Quarter),
        3 => Just(RateChoice::Half),
        2 => Just(RateChoice::ThreeQuarters),
        3 => Just(RateChoice::One),
        3 => Just(RateChoice::TwoHalf),
        2 => Just(RateChoice::Ten),
        1 => Just(RateChoice::InvalidNeg),
        1 => Just(RateChoice::InvalidNan),
        1 => Just(RateChoice::InvalidInf),
    ]
}

fn arb_moving_op() -> impl Strategy<Value = MovingOp> {
    prop_oneof![
        8 => prop_oneof![
            Just(0u64),
            Just(1),
            Just(333),
            Just(500),
            Just(1_000),
            Just(1_500),
            Just(25_000),
            Just(250_000),
            Just(1_000_000),
            Just(2_500_000),
        ]
        .prop_map(MovingOp::MoveRealTimeUs),
        6 => arb_rate_choice().prop_map(MovingOp::SetRate),
        5 => Just(MovingOp::Advance),
        4 => prop_oneof![Just(0u64), Just(500), Just(1_500), Just(300_000), Just(1_200_000)]
            .prop_map(MovingOp::AdvanceByUs),
        3 => (1u64..=500).prop_map(MovingOp::AdvanceByPastDueMs),
        1 => Just(MovingOp::AdvanceByOverflow),
        2 => Just(MovingOp::AdvanceToNow),
        2 => (1u64..=20).prop_map(MovingOp::AdvanceToBeforeNowMs),
        3 => Just(MovingOp::AdvanceToDue),
        3 => (1u64..=500).prop_map(MovingOp::AdvanceToPastDueMs),
        1 => Just(MovingOp::AdvanceToPastLast),
        5 => (0usize..4).prop_map(MovingOp::FireNamed),
        5 => Just(MovingOp::FireUnnamed),
        4 => Just(MovingOp::Step),
        2 => Just(MovingOp::CatchUp),
        3 => prop_oneof![Just(0u64), Just(200), Just(800), Just(2_500)]
            .prop_map(MovingOp::SetDelayMs),
        3 => (1u32..50).prop_map(MovingOp::TryPut),
        2 => (0usize..6).prop_map(MovingOp::Remove),
        3 => (0usize..4, any::<bool>()).prop_map(|(trans, on)| MovingOp::SwitchToggle { trans, on }),
    ]
}

proptest! {
    #![proptest_config(config(48))]

    #[test]
    fn moving_clock_rates_and_subms_precision(
        seed in proptest::collection::vec(1u32..20, 2..=4),
        initial_rate in prop_oneof![Just(0.0f64), Just(0.5), Just(1.0), Just(2.5)],
        initial_subms_us in prop_oneof![Just(0u64), Just(400), Just(999)],
        ops in proptest::collection::vec(arb_moving_op(), 25..=60),
    ) {
        let hand = ManualTime::new(start_time());
        let clock_start = start_time() + Duration::from_micros(initial_subms_us);

        let mut b = NetBuilder::new();
        b.clock(
            Clock::simulated(clock_start)
                .rate(initial_rate)
                .source(hand.clone()),
        );
        b.exposed();
        b.param("delay", Duration::from_millis(600));

        let inbox = b.place::<u32>("Inbox");
        let done = b.place::<u32>("Done");
        b.capacity(inbox, 6);
        b.seed(inbox, seed.iter().copied());

        let t_fixed = b
            .transition(
                "AfterFixed",
                (TakeArc::new(inbox).named("x"),),
                (done.named("d").passing_on("x"),),
                |x: Lent<u32>| (x.pass_on(),),
            )
            .inline()
            .timing(Timing::after(Duration::from_millis(500)))
            .id();

        let t_param = b
            .transition(
                "AfterParam",
                (TakeArc::new(inbox).named("x"),),
                (done.named("d").passing_on("x"),),
                |x: Lent<u32>| (x.pass_on(),),
            )
            .inline()
            .timing(Timing::after(Parameter::named("delay")))
            .id();

        let t_every = b
            .transition(
                "EveryGrid",
                (TakeArc::new(inbox).named("x"),),
                (done.named("d").passing_on("x"),),
                |x: Lent<u32>| (x.pass_on(),),
            )
            .inline()
            .timing(Timing::every(Duration::from_secs(2)))
            .id();

        let t_untimed = b
            .transition(
                "Untimed",
                (TakeArc::new(inbox).named("x"),),
                (done.named("d").passing_on("x"),),
                |x: Lent<u32>| (x.pass_on(),),
            )
            .inline()
            .id();

        let timed = [t_fixed, t_param, t_every];
        let all_t = [t_fixed, t_param, t_every, t_untimed];

        let mut net = b.build().expect("moving clock net builds");
        net.check_kept_answers(true);
        net.record_events(true);
        net.switch_off(t_untimed).unwrap();
        let _ = net.drain_events().count();

        let mut shadow = ShadowClock::new(clock_start, initial_rate, hand.elapsed());
        let mut prev_now = net.now();
        prop_assert_eq!(prev_now, shadow.now(hand.elapsed()));

        for (step_idx, op) in ops.into_iter().enumerate() {
            let label = format!("moving step {step_idx} ({op:?})");
            let now_before = net.now();
            prop_assert_eq!(now_before, shadow.now(hand.elapsed()), "{}: pre-step shadow", label);
            let due_before = net.next_due();
            let counts_before = net.counts();
            let rate_before = shadow.rate;

            match op {
                MovingOp::MoveRealTimeUs(us) => {
                    let delta = Duration::from_micros(us);
                    hand.move_on(delta);
                    let expected_now = shadow.now(hand.elapsed());
                    let actual_now = net.now();
                    prop_assert_eq!(
                        actual_now,
                        expected_now,
                        "{}: move_on({:?}) at rate {}",
                        label,
                        delta,
                        rate_before
                    );
                    if rate_before == 0.0 {
                        prop_assert_eq!(
                            actual_now,
                            now_before,
                            "{}: still clock moved when real time moved",
                            label
                        );
                    }
                    prop_assert_eq!(net.counts(), counts_before);
                    prop_assert_eq!(net.drain_events().count(), 0);
                }
                MovingOp::SetRate(choice) => {
                    let r = choice.as_f64();
                    let res = net.set_clock_rate(r);
                    if choice.is_valid() {
                        prop_assert!(res.is_ok(), "{}: valid rate {} refused: {:?}", label, r, res);
                        let exact = shadow.exact(hand.elapsed());
                        let _ = shadow.tell(exact);
                        shadow.set(r, exact, hand.elapsed());
                        prop_assert_eq!(
                            net.now(),
                            now_before,
                            "{}: set_clock_rate changed reading",
                            label
                        );
                        prop_assert_eq!(net.clock_rate(), Some(r + 0.0));
                    } else {
                        prop_assert!(
                            matches!(res, Err(NetError::InvalidClockRate { .. })),
                            "{}: invalid rate {} expected InvalidClockRate, got {:?}",
                            label,
                            r,
                            res
                        );
                        prop_assert_eq!(net.clock_rate(), Some(rate_before));
                        prop_assert_eq!(net.now(), now_before);
                    }
                    prop_assert_eq!(net.drain_events().count(), 0);
                }
                MovingOp::Advance => {
                    let res = net.advance();
                    prop_assert_eq!(net.counts(), counts_before);
                    prop_assert_eq!(net.drain_events().count(), 0);
                    match due_before {
                        None => {
                            prop_assert!(
                                matches!(res, Err(NetError::NothingDue)),
                                "{}: expected NothingDue, got {:?}",
                                label,
                                res
                            );
                        }
                        Some(d) if rate_before == 0.0 && d <= now_before => {
                            prop_assert!(
                                matches!(res, Err(NetError::DueFirst(ref df)) if df.due == d),
                                "{}: still clock advance expected DueFirst, got {:?}",
                                label,
                                res
                            );
                        }
                        Some(d) => {
                            // Moving clock (or still clock with d > now): ALWAYS succeeds!
                            let elapsed = hand.elapsed();
                            let exact = shadow.exact(elapsed);
                            let next_exact = exact.max(d);
                            shadow.set(rate_before, next_exact, elapsed);
                            let expected = shadow.now(elapsed);
                            assert_ok_time(
                                res,
                                expected,
                                &format!("{label}: advance() at rate {rate_before}"),
                            )?;
                        }
                    }
                }
                MovingOp::AdvanceByUs(us) => {
                    let delta = Duration::from_micros(us);
                    let elapsed = hand.elapsed();
                    let exact = shadow.exact(elapsed);
                    let res = net.advance_by(delta);
                    prop_assert_eq!(net.counts(), counts_before);
                    prop_assert_eq!(net.drain_events().count(), 0);
                    let target = exact + delta;
                    if target == exact {
                        assert_ok_time(res, now_before, &format!("{label}: advance_by(0)"))?;
                    } else if rate_before == 0.0
                        && let Some(d) = due_before
                        && (d <= now_before || target > d)
                    {
                        prop_assert!(
                            matches!(res, Err(NetError::DueFirst(ref df)) if df.due == d),
                            "{}: expected DueFirst({:?}), got {:?}",
                            label,
                            d,
                            res
                        );
                    } else {
                        shadow.set(rate_before, target, elapsed);
                        let expected = shadow.now(elapsed);
                        assert_ok_time(res, expected, &format!("{label}: advance_by({delta:?})"))?;
                    }
                }
                MovingOp::AdvanceByPastDueMs(ms) => {
                    let elapsed = hand.elapsed();
                    let exact = shadow.exact(elapsed);
                    let delta = due_before
                        .and_then(|d| d.duration_since(exact).ok())
                        .unwrap_or(Duration::ZERO)
                        + Duration::from_millis(ms);
                    let target = exact + delta;
                    let res = net.advance_by(delta);
                    prop_assert_eq!(net.counts(), counts_before);
                    prop_assert_eq!(net.drain_events().count(), 0);
                    if rate_before == 0.0 && due_before.is_some() {
                        let d = due_before.unwrap();
                        prop_assert!(
                            matches!(res, Err(NetError::DueFirst(ref df)) if df.due == d),
                            "{}: still clock past-due expected DueFirst, got {:?}",
                            label,
                            res
                        );
                    } else {
                        // On a moving clock, advancing past due is NEVER refused!
                        shadow.set(rate_before, target, elapsed);
                        let expected = shadow.now(elapsed);
                        assert_ok_time(
                            res,
                            expected,
                            &format!("{label}: moving clock past-due must succeed"),
                        )?;
                    }
                }
                MovingOp::AdvanceByOverflow => {
                    let res = net.advance_by(Duration::MAX);
                    prop_assert!(
                        matches!(res, Err(NetError::PastLastInstant { .. })),
                        "{}: expected PastLastInstant, got {:?}",
                        label,
                        res
                    );
                    prop_assert_eq!(net.now(), now_before);
                }
                MovingOp::AdvanceToNow => {
                    assert_ok_time(
                        net.advance_to(now_before),
                        now_before,
                        &format!("{label}: advance_to(now)"),
                    )?;
                    prop_assert_eq!(net.counts(), counts_before);
                }
                MovingOp::AdvanceToBeforeNowMs(ms) => {
                    let to = now_before - Duration::from_millis(ms);
                    let res = net.advance_to(to);
                    prop_assert!(
                        matches!(res, Err(NetError::BeforeNow { to: t, now: n }) if t == to && n == now_before),
                        "{}: expected BeforeNow, got {:?}",
                        label,
                        res
                    );
                }
                MovingOp::AdvanceToDue => {
                    if let Some(d) = due_before {
                        let elapsed = hand.elapsed();
                        let exact = shadow.exact(elapsed);
                        let res = net.advance_to(d);
                        prop_assert_eq!(net.counts(), counts_before);
                        if d < now_before {
                            prop_assert!(
                                matches!(res, Err(NetError::BeforeNow { .. })),
                                "{}: expected BeforeNow, got {:?}",
                                label,
                                res
                            );
                        } else if d <= exact {
                            assert_ok_time(res, now_before, &format!("{label}: advance_to <= exact"))?;
                        } else {
                            shadow.set(rate_before, d, elapsed);
                            let expected = shadow.now(elapsed);
                            assert_ok_time(res, expected, &format!("{label}: advance_to(due)"))?;
                        }
                    }
                }
                MovingOp::AdvanceToPastDueMs(ms) => {
                    let elapsed = hand.elapsed();
                    let exact = shadow.exact(elapsed);
                    let base = due_before.unwrap_or(now_before).max(now_before);
                    let to = base + Duration::from_millis(ms);
                    let target = exact.max(to);
                    let res = net.advance_to(to);
                    prop_assert_eq!(net.counts(), counts_before);
                    if rate_before == 0.0
                        && let Some(d) = due_before
                        && (d <= now_before || target > d)
                    {
                        prop_assert!(
                            matches!(res, Err(NetError::DueFirst(ref df)) if df.due == d),
                            "{}: expected DueFirst({:?}), got {:?}",
                            label,
                            d,
                            res
                        );
                    } else {
                        shadow.set(rate_before, target, elapsed);
                        let expected = shadow.now(elapsed);
                        assert_ok_time(res, expected, &format!("{label}: advance_to past due"))?;
                    }
                }
                MovingOp::AdvanceToPastLast => {
                    let res = net.advance_to(last_instant() + Duration::from_millis(1));
                    prop_assert!(
                        matches!(res, Err(NetError::PastLastInstant { .. })),
                        "{}: expected PastLastInstant, got {:?}",
                        label,
                        res
                    );
                    prop_assert_eq!(net.now(), now_before);
                }
                MovingOp::FireNamed(idx) => {
                    let t = all_t[idx % all_t.len()];
                    let due_t = net.transition_status(t).unwrap().due;
                    let res = net.fire(t);
                    if let Some(d) = due_t
                        && d > now_before
                    {
                        prop_assert!(
                            matches!(res, Err(NetError::NotDue(ref nd)) if nd.due == d && nd.transition == t),
                            "{}: expected NotDue before due, got {:?}",
                            label,
                            res
                        );
                    }
                    for ev in net.drain_events() {
                        if let Event::Launched {
                            transition,
                            launched_at,
                            due_at,
                            ..
                        } = ev
                        {
                            prop_assert_eq!(launched_at, now_before);
                            if timed.contains(&transition) {
                                let d = due_at.expect("timed transition must report due_at");
                                prop_assert!(d <= launched_at);
                            }
                        }
                    }
                }
                MovingOp::FireUnnamed => {
                    // Rule 16: among equal-priority late transitions, earliest due fires first.
                    let untimed_ready = net.firable().unwrap().contains(&t_untimed);
                    let earliest_due_ready = timed
                        .iter()
                        .filter_map(|&t| net.transition_status(t).unwrap().due.filter(|&d| d <= now_before).map(|d| (d, t)))
                        .min_by_key(|&(d, _)| d)
                        .map(|(d, _)| d);
                    let fired = net.fire(None).unwrap();
                    if let Some(f) = fired
                        && timed.contains(&f.transition())
                    {
                        let d = f.due_at().expect("timed launch has due_at");
                        prop_assert!(d <= now_before);
                        if !untimed_ready
                            && let Some(min_d) = earliest_due_ready
                        {
                            prop_assert_eq!(
                                d,
                                min_d,
                                "{}: earliest due transition should fire first among equal priority",
                                label
                            );
                        }
                    }
                    let _ = net.drain_events().count();
                }
                MovingOp::Step => {
                    let _ = net.step();
                    let _ = net.drain_events().count();
                }
                MovingOp::CatchUp => {
                    prop_assert!(net.catch_up().is_empty());
                    let _ = net.drain_events().count();
                }
                MovingOp::SetDelayMs(ms) => {
                    net.set_param("delay", Duration::from_millis(ms)).unwrap();
                    let _ = net.drain_events().count();
                }
                MovingOp::TryPut(val) => {
                    let _ = net.try_put(inbox, val);
                    let _ = net.drain_events().count();
                }
                MovingOp::Remove(slot) => {
                    let toks: Vec<TokenId> = net.tokens(inbox.id()).map(|(id, _)| id).collect();
                    if !toks.is_empty() {
                        let _ = net.remove(inbox.id(), toks[slot % toks.len()]);
                    }
                    let _ = net.drain_events().count();
                }
                MovingOp::SwitchToggle { trans, on } => {
                    let t = all_t[trans % all_t.len()];
                    if on {
                        net.switch_on(t).unwrap();
                    } else {
                        net.switch_off(t).unwrap();
                    }
                    let _ = net.drain_events().count();
                }
            }

            // Post-step invariants: monotonicity, exact shadow agreement, next_due, recheck_in, kept answers.
            let now = net.now();
            prop_assert!(is_whole_ms(now), "{}: now not whole ms", label);
            prop_assert!(
                now >= prev_now,
                "{}: clock moved backward {:?} < {:?}",
                label,
                now,
                prev_now
            );
            prop_assert_eq!(
                now,
                shadow.now(hand.elapsed()),
                "{}: post-step shadow mismatch",
                label
            );
            prop_assert_eq!(net.clock_rate(), Some(shadow.rate));

            // Trigger kept-answer & readiness checks.
            let firable = net.firable().unwrap();
            let _ = net.enabled();
            let _ = net.transition_statuses();
            let next_due = net.next_due();

            let mut min_due: Option<SystemTime> = None;
            let mut min_future_due: Option<SystemTime> = None;
            for &t in &timed {
                if let Some(d) = net.transition_status(t).unwrap().due {
                    min_due = Some(min_due.map_or(d, |m| m.min(d)));
                    if d > now {
                        min_future_due = Some(min_future_due.map_or(d, |m| m.min(d)));
                    } else {
                        prop_assert!(
                            firable.contains(&t),
                            "{}: due timed transition {:?} missing from firable",
                            label,
                            t
                        );
                    }
                }
            }
            prop_assert_eq!(next_due, min_due, "{}: next_due mismatch", label);

            // Check recheck_in() rate scaling invariant.
            let recheck_in = net.recheck_in();
            match (shadow.rate == 0.0, min_future_due) {
                (_, None) | (true, Some(_)) => {
                    prop_assert_eq!(
                        recheck_in,
                        None,
                        "{}: expected recheck_in None (rate {}, future {:?})",
                        label,
                        shadow.rate,
                        min_future_due
                    );
                }
                (false, Some(future_due)) => {
                    let wait = recheck_in.expect("moving clock with future due must have recheck_in");
                    let exact = shadow.exact(hand.elapsed());
                    let ahead = future_due.duration_since(exact).unwrap_or(Duration::ZERO);
                    let expected = nanos_f64((ahead.as_nanos() as f64 / shadow.rate).ceil());
                    prop_assert_eq!(
                        wait,
                        expected,
                        "{}: recheck_in rate scaling mismatch at rate {}",
                        label,
                        shadow.rate
                    );
                }
            }

            prev_now = now;
        }
    }
}

// =============================================================================
// Suite 4: Deadlines, real-time limits, and retries under `ManualTime`
// =============================================================================

#[derive(Debug, Clone)]
struct PlannedFailure(&'static str);

impl std::fmt::Display for PlannedFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for PlannedFailure {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GatedAction {
    Succeed,
    Fail,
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
    released: BTreeMap<u64, GatedAction>,
    shutdown: bool,
}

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

    fn park(self: &Arc<Self>, firing: FiringId) -> GatedAction {
        let mut s = self.lock();
        s.active_threads += 1;
        let _exit = ThreadExitGuard {
            hub: Arc::clone(self),
        };
        if s.shutdown {
            return GatedAction::Fail;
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
            "clock GateHub ticket {ticket} never released"
        );
        s.released.remove(&ticket).unwrap_or(GatedAction::Fail)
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
        action: GatedAction,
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

    fn release_all_matching(
        &self,
        action: GatedAction,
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

    fn shutdown_and_drain(&self) {
        let mut s = self.lock();
        s.shutdown = true;
        for entry in std::mem::take(&mut s.waiting) {
            s.released.insert(entry.ticket, GatedAction::Fail);
        }
        self.changed.notify_all();
        let _ = self
            .changed
            .wait_timeout_while(s, Duration::from_secs(5), |st| st.active_threads > 0);
    }
}

/// RAII guard guaranteeing every gated thread unblocks and exits even on failure/panic.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FiringPhase {
    Reserved,
    InFlight {
        try_number: u32,
        try_started_elapsed: Duration,
    },
    BetweenTries {
        try_number: u32,
        failed_at: SystemTime,
        wait_failed: bool,
    },
    EndedLanded,
    EndedFailed(FailureKind),
}

#[derive(Debug, Clone)]
struct FiringRecord {
    transition: TransitionId,
    phase: FiringPhase,
    ever_launched: bool,
    deadline_at: Option<SystemTime>,
    real_time_limit: Duration,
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

struct ClockLifecycleAudit {
    places: BTreeMap<PlaceId, PlaceLimits>,
    prev_counts: BTreeMap<PlaceId, usize>,
    inline_transitions: BTreeSet<TransitionId>,
    all_transitions: Vec<TransitionId>,
    real_time_limits: BTreeMap<TransitionId, Duration>,
    max_firing_id: u64,
    firings: BTreeMap<u64, FiringRecord>,
    ever_ended: BTreeSet<u64>,
    abandoned_functions: BTreeMap<u64, usize>,
    live_tokens: BTreeMap<TokenId, TokenLoc>,
    handles: BTreeMap<u64, Firing>,
    expected_arrivals: usize,
    prev_now: SystemTime,
}

impl ClockLifecycleAudit {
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
                assert!(prev.is_none(), "duplicate initial token {tid:?}");
            }
        }
        let mut inline_transitions = BTreeSet::new();
        let mut all_transitions = Vec::new();
        let mut real_time_limits = BTreeMap::new();
        for (tid, info) in net.transitions() {
            all_transitions.push(tid);
            real_time_limits.insert(tid, info.real_time_limit);
            if info.runs == petritype::Runs::Inline {
                inline_transitions.insert(tid);
            }
        }
        Self {
            places,
            prev_counts,
            inline_transitions,
            all_transitions,
            real_time_limits,
            max_firing_id: 0,
            firings: BTreeMap::new(),
            ever_ended: BTreeSet::new(),
            abandoned_functions: BTreeMap::new(),
            live_tokens,
            handles: BTreeMap::new(),
            expected_arrivals: 0,
            prev_now: net.now(),
        }
    }

    fn record_handle(&mut self, f: Firing) {
        self.handles.entry(f.id().get()).or_insert(f);
    }

    fn record_handles(&mut self, fs: &[Firing]) {
        for f in fs {
            self.record_handle(f.clone());
        }
    }

    /// Marks between-tries firings of `transition` as having a failed wait
    /// when a parameter change causes wait rework to fail.
    fn mark_wait_failed(&mut self, transition: TransitionId, failed: bool) {
        for rec in self.firings.values_mut() {
            if rec.transition == transition
                && let FiringPhase::BetweenTries {
                    ref mut wait_failed,
                    ..
                } = rec.phase
            {
                *wait_failed = failed;
            }
        }
    }

    fn check(
        &mut self,
        net: &mut Net,
        hand: &ManualTime,
        hub: &GateHub,
        ended_returns: Option<&[Firing]>,
        swept_at: Option<(SystemTime, Duration)>,
        step_label: &str,
    ) -> Result<(), TestCaseError> {
        let now = net.now();
        prop_assert!(
            is_whole_ms(now),
            "{}: now {:?} is not a whole ms",
            step_label,
            now
        );
        prop_assert!(
            now >= self.prev_now,
            "{}: clock moved backward {:?} < {:?}",
            step_label,
            now,
            self.prev_now
        );
        self.prev_now = now;

        let events: Vec<Event> = net.drain_events().collect();
        let mut ended_this_step: BTreeSet<u64> = BTreeSet::new();
        let mut threaded_launched_this_step: Vec<u64> = Vec::new();
        let mut failed_this_step: BTreeSet<u64> = BTreeSet::new();
        let elapsed_now = hand.elapsed();

        for event in &events {
            match event {
                Event::Added {
                    place,
                    token,
                    firing: None,
                } => {
                    prop_assert!(!self.live_tokens.contains_key(token));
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
                        prop_assert_eq!(actual, *place);
                        prop_assert!(readers.is_empty());
                    }
                    other => {
                        return Err(TestCaseError::fail(format!(
                            "{step_label}: Removed non-InPlace token {token:?}: {other:?}"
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
                    prop_assert!(fid > self.max_firing_id);
                    prop_assert!(!self.firings.contains_key(&fid));
                    self.max_firing_id = fid;
                    self.firings.insert(
                        fid,
                        FiringRecord {
                            transition: *transition,
                            phase: FiringPhase::Reserved,
                            ever_launched: false,
                            deadline_at: None,
                            real_time_limit: self.real_time_limits[transition],
                        },
                    );
                    self.apply_input_tokens(fid, tokens, step_label)?;
                }
                Event::Launched {
                    firing,
                    transition,
                    tokens,
                    deadline_at,
                    ..
                } => {
                    let fid = firing.get();
                    if let Some(toks) = tokens {
                        prop_assert!(fid > self.max_firing_id);
                        prop_assert!(!self.firings.contains_key(&fid));
                        self.max_firing_id = fid;
                        self.firings.insert(
                            fid,
                            FiringRecord {
                                transition: *transition,
                                phase: FiringPhase::InFlight {
                                    try_number: 1,
                                    try_started_elapsed: elapsed_now,
                                },
                                ever_launched: true,
                                deadline_at: *deadline_at,
                                real_time_limit: self.real_time_limits[transition],
                            },
                        );
                        self.apply_input_tokens(fid, toks, step_label)?;
                    } else {
                        let rec = self.firings.get_mut(&fid).ok_or_else(|| {
                            TestCaseError::fail(format!(
                                "{step_label}: Launched for unknown firing {firing:?}"
                            ))
                        })?;
                        prop_assert_eq!(rec.phase, FiringPhase::Reserved);
                        prop_assert_eq!(rec.transition, *transition);
                        rec.phase = FiringPhase::InFlight {
                            try_number: 1,
                            try_started_elapsed: elapsed_now,
                        };
                        rec.ever_launched = true;
                        rec.deadline_at = *deadline_at;
                    }
                    if let Some(d) = deadline_at {
                        prop_assert!(is_whole_ms(*d), "{}: deadline_at not whole ms", step_label);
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
                    match rec.phase {
                        FiringPhase::InFlight {
                            try_number: active_try,
                            ..
                        } => prop_assert_eq!(active_try, *try_number),
                        other => {
                            return Err(TestCaseError::fail(format!(
                                "{step_label}: TryFailed in phase {other:?}"
                            )));
                        }
                    }
                    rec.phase = FiringPhase::BetweenTries {
                        try_number: *try_number,
                        failed_at: now,
                        wait_failed: false,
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
                        FiringPhase::BetweenTries {
                            try_number: prev, ..
                        } => prop_assert_eq!(*try_number, prev + 1),
                        other => {
                            return Err(TestCaseError::fail(format!(
                                "{step_label}: TryLaunched in phase {other:?}"
                            )));
                        }
                    }
                    rec.phase = FiringPhase::InFlight {
                        try_number: *try_number,
                        try_started_elapsed: elapsed_now,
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
                        "{}: Landed in non-InFlight phase {:?}",
                        step_label,
                        rec.phase
                    );
                    rec.phase = FiringPhase::EndedLanded;
                    prop_assert!(
                        ended_this_step.insert(fid),
                        "{}: firing {:?} ended twice in one step",
                        step_label,
                        firing
                    );
                    prop_assert!(
                        self.ever_ended.insert(fid),
                        "{}: firing {:?} ended more than once across steps",
                        step_label,
                        firing
                    );
                    self.release_reads(fid);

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
                            prop_assert!(passed_on.insert(placed.id));
                        } else {
                            prop_assert!(!self.live_tokens.contains_key(&placed.id));
                        }
                        self.live_tokens.insert(
                            placed.id,
                            TokenLoc::InPlace {
                                place: placed.place,
                                readers: BTreeSet::new(),
                            },
                        );
                    }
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
                        FiringPhase::Reserved | FiringPhase::BetweenTries { .. } => {
                            prop_assert!(!*abandoned);
                        }
                        FiringPhase::InFlight { .. } => {}
                        other => {
                            return Err(TestCaseError::fail(format!(
                                "{step_label}: double-ending Failed in phase {other:?}"
                            )));
                        }
                    }
                    rec.phase = FiringPhase::EndedFailed(*kind);
                    prop_assert!(ended_this_step.insert(fid));
                    prop_assert!(
                        self.ever_ended.insert(fid),
                        "{}: firing {:?} failed after already ending",
                        step_label,
                        firing
                    );
                    failed_this_step.insert(fid);
                    if *abandoned {
                        *self.abandoned_functions.entry(fid).or_insert(0) += 1;
                    }
                    self.release_reads(fid);

                    let expected_taken: BTreeMap<TokenId, PlaceId> = self
                        .live_tokens
                        .iter()
                        .filter_map(|(tid, loc)| match loc {
                            TokenLoc::Taken { place, by } if *by == fid => Some((*tid, *place)),
                            _ => None,
                        })
                        .collect();
                    let mut actual_put_back = BTreeMap::new();
                    for placed in put_back {
                        prop_assert!(actual_put_back.insert(placed.id, placed.place).is_none());
                    }
                    prop_assert_eq!(actual_put_back, expected_taken);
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
                        "{step_label}: unexpected event: {other:?}"
                    )));
                }
            }
        }

        // Wait for any newly launched threaded functions (that did not fail
        // at launch before spawning, e.g. deadline == launch or
        // DeadlineFailed) to arrive at GateHub.
        let newly_spawned = threaded_launched_this_step
            .iter()
            .filter(|fid| !failed_this_step.contains(fid))
            .count();
        if newly_spawned > 0 {
            self.expected_arrivals += newly_spawned;
            hub.wait_arrived(self.expected_arrivals);
        }

        // Verify exact-once return lists for `catch_up` / `cancel_in_flight`.
        if let Some(returned) = ended_returns {
            let mut returned_ids = BTreeSet::new();
            for f in returned {
                prop_assert!(
                    returned_ids.insert(f.id().get()),
                    "{}: duplicate firing {:?} returned as ended",
                    step_label,
                    f.id()
                );
                prop_assert!(
                    f.outcome().is_some(),
                    "{}: non-ended firing {:?} returned by catch_up/cancel_in_flight",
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

        // Sweep completeness check after `catch_up()`: nothing already overdue
        // at `(sweep_now, sweep_elapsed)` may remain active.
        if let Some((sweep_now, sweep_elapsed)) = swept_at {
            for (&fid, rec) in &self.firings {
                match rec.phase {
                    FiringPhase::InFlight {
                        try_started_elapsed,
                        ..
                    } => {
                        if let Some(d) = rec.deadline_at {
                            prop_assert!(
                                d > sweep_now,
                                "{}: in-flight firing {} with expired deadline {:?} <= {:?} not swept by catch_up",
                                step_label,
                                fid,
                                d,
                                sweep_now
                            );
                        }
                        if try_started_elapsed <= sweep_elapsed {
                            let ran = sweep_elapsed.saturating_sub(try_started_elapsed);
                            prop_assert!(
                                ran < rec.real_time_limit,
                                "{}: in-flight firing {} past real_time_limit ({:?} >= {:?}) not swept by catch_up",
                                step_label,
                                fid,
                                ran,
                                rec.real_time_limit
                            );
                        }
                    }
                    FiringPhase::BetweenTries { wait_failed, .. } => {
                        if let Some(d) = rec.deadline_at {
                            prop_assert!(
                                d > sweep_now,
                                "{}: between-tries firing {} with expired deadline {:?} <= {:?} not swept by catch_up",
                                step_label,
                                fid,
                                d,
                                sweep_now
                            );
                        }
                        prop_assert!(
                            !wait_failed,
                            "{}: between-tries firing {} with failed wait not swept by catch_up",
                            step_label,
                            fid
                        );
                    }
                    _ => {}
                }
            }
        }

        // Trigger kept-answer & readiness checks.
        let _ = net.enabled();
        let _ = net.firable();
        let _ = net.transition_statuses();
        let _ = net.next_due();

        // Active firing lists & Summary consistency.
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

        prop_assert_eq!(actual_in_flight.len(), in_flight.len());
        prop_assert_eq!(actual_reserved.len(), reserved.len());
        prop_assert_eq!(actual_between.len(), between.len());
        prop_assert_eq!(
            &actual_in_flight,
            &expected_in_flight,
            "{}: in_flight mismatch",
            step_label
        );
        prop_assert_eq!(
            &actual_reserved,
            &expected_reserved,
            "{}: reserved mismatch",
            step_label
        );
        prop_assert_eq!(
            &actual_between,
            &expected_between,
            "{}: between_tries mismatch",
            step_label
        );

        // No active firing may appear in `ever_ended`.
        prop_assert!(actual_in_flight.is_disjoint(&self.ever_ended));
        prop_assert!(actual_reserved.is_disjoint(&self.ever_ended));
        prop_assert!(actual_between.is_disjoint(&self.ever_ended));

        // Summary agreement.
        prop_assert_eq!(summary.in_flight, in_flight.len());
        prop_assert_eq!(summary.reserved, reserved.len());
        prop_assert_eq!(summary.between_tries, between.len());
        prop_assert_eq!(summary.abandoned, abandoned.len());
        let expected_abandoned_total: usize = self.abandoned_functions.values().sum();
        prop_assert_eq!(abandoned.len(), expected_abandoned_total);

        // Verify deadline_at consistency across active firing views.
        for f in &in_flight {
            prop_assert_eq!(f.deadline_at, self.firings[&f.firing.get()].deadline_at);
        }
        for f in &between {
            prop_assert_eq!(f.deadline_at, self.firings[&f.firing.get()].deadline_at);
        }

        // Counts consistency.
        let mut expected_total = Counts::default();
        for &t in &self.all_transitions {
            let mut tc = Counts::default();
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
                "{}: transition_counts",
                step_label
            );
            expected_total.reserved += tc.reserved;
            expected_total.launched += tc.launched;
            expected_total.landed += tc.landed;
            expected_total.failed += tc.failed;
        }
        prop_assert_eq!(net.counts(), expected_total, "{}: net.counts()", step_label);

        // Token accounting & place limits.
        let mut seen_in_places = BTreeSet::new();
        for (&pid, &limits) in &self.places {
            let actual_ids: Vec<TokenId> = net.tokens(pid).map(|(id, _)| id).collect();
            prop_assert_eq!(actual_ids.len(), net.count(pid));
            let actual_set: BTreeSet<TokenId> = actual_ids.iter().copied().collect();
            prop_assert_eq!(actual_set.len(), actual_ids.len());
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
                "{}: place {:?} tokens",
                step_label,
                pid
            );
            for tid in actual_ids {
                prop_assert!(seen_in_places.insert(tid));
            }
            let before = self.prev_counts[&pid];
            let after = net.count(pid);
            if after < before {
                prop_assert!(after >= limits.minimum as usize);
            }
            self.prev_counts.insert(pid, after);
        }

        // Place Holding & capacity checks.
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
            prop_assert_eq!(h.present, net.count(pid) as u32);
            prop_assert_eq!(h.out, expected_out);
            prop_assert_eq!(h.coming, coming);
            prop_assert_eq!(h.held, h.present + h.out + h.coming);
            if let Some(cap) = limits.capacity {
                prop_assert!(h.held <= cap);
                prop_assert_eq!(h.room, Some(cap - h.held));
            }
        }

        // Firing handle consistency.
        for (&fid, handle) in &self.handles {
            let rec = &self.firings[&fid];
            prop_assert_eq!(handle.deadline_at(), rec.deadline_at);
            match rec.phase {
                FiringPhase::Reserved => {
                    prop_assert!(handle.is_reserved());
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
                    prop_assert!(handle.is_between_tries());
                    prop_assert!(handle.outcome().is_none());
                }
                FiringPhase::EndedLanded => {
                    prop_assert!(handle.outcome().is_some_and(Outcome::landed));
                }
                FiringPhase::EndedFailed(kind) => {
                    prop_assert_eq!(
                        handle.outcome().and_then(Outcome::failure).map(|f| f.kind),
                        Some(kind)
                    );
                }
            }
        }

        // Waiting reason check when reserved firings exist and nothing (including due retries) can launch.
        let any_due_try = between
            .iter()
            .any(|b| b.next_try_at <= now && net.is_switched_on(b.transition));
        if !reserved.is_empty()
            && in_flight.is_empty()
            && !any_due_try
            && net.firable().unwrap().is_empty()
        {
            let waiting = net.waiting();
            prop_assert!(
                matches!(&waiting, Some(Waiting::Launch(launch))
                    if reserved.iter().any(|each| each.firing == launch.firing)),
                "{:?}",
                waiting
            );
        }

        Ok(())
    }

    fn apply_input_tokens(
        &mut self,
        fid: u64,
        tokens: &[petritype::InputToken],
        step_label: &str,
    ) -> Result<(), TestCaseError> {
        for tok in tokens {
            match tok.does {
                Does::Take => match self.live_tokens.get_mut(&tok.id) {
                    Some(loc @ TokenLoc::InPlace { .. }) => {
                        if let TokenLoc::InPlace { place, readers } = loc {
                            prop_assert_eq!(*place, tok.place);
                            prop_assert!(readers.is_empty());
                        }
                        *loc = TokenLoc::Taken {
                            place: tok.place,
                            by: fid,
                        };
                    }
                    other => {
                        return Err(TestCaseError::fail(format!(
                            "{step_label}: firing {fid} took non-InPlace token {:?}: {other:?}",
                            tok.id
                        )));
                    }
                },
                Does::Read => match self.live_tokens.get_mut(&tok.id) {
                    Some(TokenLoc::InPlace { place, readers }) => {
                        prop_assert_eq!(*place, tok.place);
                        readers.insert(fid);
                    }
                    other => {
                        return Err(TestCaseError::fail(format!(
                            "{step_label}: firing {fid} read non-InPlace token {:?}: {other:?}",
                            tok.id
                        )));
                    }
                },
                _ => {}
            }
        }
        Ok(())
    }

    fn release_reads(&mut self, fid: u64) {
        for loc in self.live_tokens.values_mut() {
            if let TokenLoc::InPlace { readers, .. } = loc {
                readers.remove(&fid);
            }
        }
    }
}

/// Non-blocking threaded launch configuration.
const ROOM: Launch = Launch {
    threads: NonZeroUsize::new(4),
    wait: false,
};

#[derive(Debug, Clone, Copy)]
enum InlineOutcome {
    Succeed,
    Fail,
}

#[derive(Debug, Clone, Copy)]
enum RetryWaitParam {
    Zero,
    Ms(u64),
    OverflowMax,
}

#[derive(Debug, Clone, Copy)]
enum DeadlineLenParam {
    Zero,
    Ms(u64),
    OverflowMax,
}

#[derive(Debug, Clone, Copy)]
enum ReleaseTiming {
    Immediately,
    MoveRealTimeBeforeLimit,
    AdvanceToDeadline,
    MoveRealTimePastLimit,
}

#[derive(Debug, Clone, Copy)]
enum DeadlineOp {
    MoveRealTimeMs(u64),
    Advance,
    AdvanceByMs(u64),
    AdvanceToNextDue,
    SetRate(u8),
    SetRetryWait(RetryWaitParam),
    SetDeadlineLen(DeadlineLenParam),
    SetWaitOk(bool),
    QueueInlineOutcome(InlineOutcome),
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
        succeed: bool,
        timing: ReleaseTiming,
        catch_up_after: bool,
    },
    ReleaseAbandoned {
        catch_up_after: bool,
    },
    CatchUp,
    CancelInFlight,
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

fn arb_deadline_op() -> impl Strategy<Value = DeadlineOp> {
    prop_oneof![
        5 => prop_oneof![Just(200u64), Just(600), Just(1_200), Just(2_500)]
            .prop_map(DeadlineOp::MoveRealTimeMs),
        5 => Just(DeadlineOp::Advance),
        4 => prop_oneof![Just(0u64), Just(300), Just(1_000), Just(3_000)]
            .prop_map(DeadlineOp::AdvanceByMs),
        3 => Just(DeadlineOp::AdvanceToNextDue),
        3 => (0u8..4).prop_map(DeadlineOp::SetRate),
        4 => prop_oneof![
            2 => Just(RetryWaitParam::Zero),
            3 => Just(RetryWaitParam::Ms(200)),
            3 => Just(RetryWaitParam::Ms(1_000)),
            2 => Just(RetryWaitParam::Ms(4_000)),
            2 => Just(RetryWaitParam::OverflowMax),
        ]
        .prop_map(DeadlineOp::SetRetryWait),
        4 => prop_oneof![
            2 => Just(DeadlineLenParam::Zero),
            3 => Just(DeadlineLenParam::Ms(1_000)),
            3 => Just(DeadlineLenParam::Ms(2_500)),
            2 => Just(DeadlineLenParam::Ms(5_000)),
            2 => Just(DeadlineLenParam::OverflowMax),
        ]
        .prop_map(DeadlineOp::SetDeadlineLen),
        3 => any::<bool>().prop_map(DeadlineOp::SetWaitOk),
        3 => any::<bool>().prop_map(|ok| {
            DeadlineOp::QueueInlineOutcome(if ok {
                InlineOutcome::Succeed
            } else {
                InlineOutcome::Fail
            })
        }),
        6 => (0usize..4).prop_map(DeadlineOp::FireNamed),
        4 => Just(DeadlineOp::FireUnnamed),
        3 => Just(DeadlineOp::Step),
        4 => (0usize..4).prop_map(|slot| DeadlineOp::LaunchReserved { slot }),
        2 => Just(DeadlineOp::CancelByTransition),
        3 => (0usize..4).prop_map(|slot| DeadlineOp::CancelByFiringId { slot }),
        6 => (
            0usize..4,
            any::<bool>(),
            prop_oneof![
                4 => Just(ReleaseTiming::Immediately),
                2 => Just(ReleaseTiming::MoveRealTimeBeforeLimit),
                2 => Just(ReleaseTiming::AdvanceToDeadline),
                2 => Just(ReleaseTiming::MoveRealTimePastLimit),
            ],
            any::<bool>(),
        )
            .prop_map(|(slot, succeed, timing, catch_up_after)| {
                DeadlineOp::ReleaseGate {
                    slot,
                    succeed,
                    timing,
                    catch_up_after,
                }
            }),
        4 => any::<bool>().prop_map(|catch_up_after| DeadlineOp::ReleaseAbandoned {
            catch_up_after,
        }),
        6 => Just(DeadlineOp::CatchUp),
        2 => Just(DeadlineOp::CancelInFlight),
        3 => (0usize..4, any::<bool>()).prop_map(|(trans, on)| DeadlineOp::SwitchToggle { trans, on }),
        3 => (0usize..2, 1u32..50).prop_map(|(place, val)| DeadlineOp::TryPut { place, val }),
        2 => (0usize..2, 0usize..6).prop_map(|(place, slot)| DeadlineOp::Remove { place, slot }),
    ]
}

struct DeadlineFixture {
    net: Net,
    hand: ManualTime,
    places: [PlaceRef<u32>; 3],
    transitions: [TransitionId; 4],
    reserved_t: TransitionId,
    wait_fn_t: TransitionId,
    hub: Arc<GateHub>,
    inline_outcomes: Arc<Mutex<VecDeque<InlineOutcome>>>,
}

fn build_deadline_fixture(jobs_seed: &[u32], queue_seed: &[u32]) -> DeadlineFixture {
    let hub = GateHub::new();
    let inline_outcomes: Arc<Mutex<VecDeque<InlineOutcome>>> = Arc::default();
    let hand = ManualTime::new(start_time());

    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start_time()).source(hand.clone()));
    b.exposed();

    let jobs = b.place::<u32>("Jobs");
    let queue = b.place::<u32>("Queue");
    let done = b.place::<u32>("Done");
    b.capacity(jobs, 6);
    b.minimum(jobs, 1);
    b.capacity(queue, 5);
    b.seed(jobs, jobs_seed.iter().copied());
    b.seed(queue, queue_seed.iter().copied());

    b.param("retry_wait", Duration::from_millis(800));
    b.param("deadline_len", Duration::from_millis(2_500));
    b.param("wait_ok", true);

    // T0: Threaded gated + waits_for_launch + parameterized net_time_deadline +
    // real_time_limit + tries(3) + parameterized wait_between_tries.
    let h0 = Arc::clone(&hub);
    let t_gated_reserved = b
        .transition(
            "GatedBothLimits",
            (TakeArc::new(jobs).named("job"), AskFiring),
            (done.named("done").passing_on("job"),),
            move |job: Lent<u32>, info: FiringInfo| -> Result<(PassOn<u32>,), PlannedFailure> {
                match h0.park(info.id()) {
                    GatedAction::Succeed => Ok((job.pass_on(),)),
                    GatedAction::Fail => Err(PlannedFailure("gated fail")),
                }
            },
        )
        .auto_concurrency(2)
        .waits_for_launch()
        .tries(3)
        .wait_between_tries(Timing::after(Parameter::named("retry_wait")))
        .net_time_deadline(Timing::after(Parameter::named("deadline_len")))
        .real_time_limit(Duration::from_millis(2_000))
        .id();

    // T1: Threaded gated + wait_function (can fail on rework) + net_time_deadline + real_time_limit.
    let h1 = Arc::clone(&hub);
    let t_gated_wait_fn = b
        .transition(
            "GatedWaitFn",
            (TakeArc::new(queue).named("q"), AskFiring),
            (done.named("done").passing_on("q"),),
            move |q: Lent<u32>, info: FiringInfo| -> Result<(PassOn<u32>,), PlannedFailure> {
                match h1.park(info.id()) {
                    GatedAction::Succeed => Ok((q.pass_on(),)),
                    GatedAction::Fail => Err(PlannedFailure("wait_fn gated fail")),
                }
            },
        )
        .tries(3)
        .wait_between_tries(Timing::wait_function(
            "gated_wait",
            ("wait_ok",),
            |start: SystemTime, try_number: u32, ok: &bool| {
                if *ok {
                    start.checked_add(Duration::from_millis(500 * u64::from(try_number)))
                } else {
                    None
                }
            },
        ))
        .net_time_deadline(Timing::after(Duration::from_millis(3_000)))
        .real_time_limit(Duration::from_millis(2_500))
        .id();

    // T2: Inline + doubling wait_between_tries + parameterized net_time_deadline + real_time_limit.
    let q2 = Arc::clone(&inline_outcomes);
    let t_inline_retry = b
        .transition(
            "InlineDeadlineRetry",
            (TakeArc::new(jobs).named("job"),),
            (queue.named("q").passing_on("job"),),
            move |job: Lent<u32>| -> Result<(PassOn<u32>,), PlannedFailure> {
                let outcome = q2
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .pop_front()
                    .unwrap_or(InlineOutcome::Fail);
                match outcome {
                    InlineOutcome::Succeed => Ok((job.pass_on(),)),
                    InlineOutcome::Fail => Err(PlannedFailure("inline retry fail")),
                }
            },
        )
        .inline()
        .tries(3)
        .wait_between_tries(Timing::doubling(Duration::from_millis(400)))
        .net_time_deadline(Timing::after(Parameter::named("deadline_len")))
        .real_time_limit(Duration::from_millis(1_500))
        .id();

    // T3: Untimed inline transition.
    let t_untimed = b
        .transition(
            "UntimedInline",
            (TakeArc::new(queue).named("q"),),
            (done.named("done").passing_on("q"),),
            |q: Lent<u32>| (q.pass_on(),),
        )
        .inline()
        .id();

    let mut net = b.build().expect("deadline retry net builds");
    net.check_kept_answers(true);
    net.record_events(true);

    DeadlineFixture {
        net,
        hand,
        places: [jobs, queue, done],
        transitions: [t_gated_reserved, t_gated_wait_fn, t_inline_retry, t_untimed],
        reserved_t: t_gated_reserved,
        wait_fn_t: t_gated_wait_fn,
        hub,
        inline_outcomes,
    }
}

proptest! {
    #![proptest_config(config(32))]

    #[test]
    fn deadlines_real_time_limits_and_retries_under_manual_time(
        jobs_seed in proptest::collection::vec(1u32..20, 2..=4),
        queue_seed in proptest::collection::vec(1u32..20, 1..=3),
        ops in proptest::collection::vec(arb_deadline_op(), 20..=45),
    ) {
        let DeadlineFixture {
            mut net,
            hand,
            places,
            transitions,
            reserved_t,
            wait_fn_t,
            hub,
            inline_outcomes,
        } = build_deadline_fixture(&jobs_seed, &queue_seed);

        let _guard = GateGuard::new(Arc::clone(&hub));
        let returns = Returns::of(&mut net);
        let mut audit = ClockLifecycleAudit::new(&net);
        audit.check(&mut net, &hand, &hub, None, None, "deadline init")?;

        for (step_idx, op) in ops.into_iter().enumerate() {
            let label = format!("deadline step {step_idx} ({op:?})");
            let mut ended_returns: Option<Vec<Firing>> = None;
            let mut swept_at: Option<(SystemTime, Duration)> = None;

            match op {
                DeadlineOp::MoveRealTimeMs(ms) => {
                    hand.move_on(Duration::from_millis(ms));
                }
                DeadlineOp::Advance => {
                    let now_before = net.now();
                    let due_before = net.next_due();
                    let rate = net.clock_rate().unwrap();
                    let res = net.advance();
                    if rate == 0.0 {
                        match due_before {
                            None => prop_assert!(matches!(res, Err(NetError::NothingDue))),
                            Some(d) if d <= now_before => {
                                prop_assert!(
                                    matches!(res, Err(NetError::DueFirst(ref df)) if df.due == d),
                                    "{}: still advance expected DueFirst({:?}), got {:?}",
                                    label,
                                    d,
                                    res
                                );
                            }
                            Some(d) => assert_ok_time(res, d, &format!("{label}: advance"))?,
                        }
                    } else if due_before.is_none() {
                        prop_assert!(matches!(res, Err(NetError::NothingDue)));
                    } else {
                        prop_assert!(res.is_ok());
                    }
                }
                DeadlineOp::AdvanceByMs(ms) => {
                    let delta = Duration::from_millis(ms);
                    let now_before = net.now();
                    let due_before = net.next_due();
                    let rate = net.clock_rate().unwrap();
                    let res = net.advance_by(delta);
                    if delta.is_zero() {
                        assert_ok_time(res, now_before, &format!("{label}: advance_by(0)"))?;
                    } else if rate == 0.0
                        && let Some(d) = due_before
                        && (d <= now_before || now_before + delta > d)
                    {
                        prop_assert!(
                            matches!(res, Err(NetError::DueFirst(ref df)) if df.due == d),
                            "{}: expected DueFirst({:?}), got {:?}",
                            label,
                            d,
                            res
                        );
                    }
                }
                DeadlineOp::AdvanceToNextDue => {
                    if let Some(d) = net.next_due() {
                        let now_before = net.now();
                        let res = net.advance_to(d);
                        if d < now_before {
                            prop_assert!(
                                matches!(res, Err(NetError::BeforeNow { .. })),
                                "{}: expected BeforeNow, got {:?}",
                                label,
                                res
                            );
                        } else if d == now_before {
                            assert_ok_time(res, now_before, &format!("{label}: advance_to(due==now)"))?;
                        } else {
                            assert_ok_time(res, d, &format!("{label}: advance_to(due)"))?;
                        }
                    }
                }
                DeadlineOp::SetRate(idx) => {
                    let r = match idx % 4 {
                        0 => 0.0,
                        1 => 0.5,
                        2 => 1.0,
                        _ => 2.0,
                    };
                    net.set_clock_rate(r).unwrap();
                }
                DeadlineOp::SetRetryWait(choice) => {
                    let dur = match choice {
                        RetryWaitParam::Zero => Duration::ZERO,
                        RetryWaitParam::Ms(ms) => Duration::from_millis(ms),
                        RetryWaitParam::OverflowMax => Duration::MAX,
                    };
                    net.set_param("retry_wait", dur).unwrap();
                    audit.mark_wait_failed(reserved_t, matches!(choice, RetryWaitParam::OverflowMax));
                }
                DeadlineOp::SetDeadlineLen(choice) => {
                    let dur = match choice {
                        DeadlineLenParam::Zero => Duration::ZERO,
                        DeadlineLenParam::Ms(ms) => Duration::from_millis(ms),
                        DeadlineLenParam::OverflowMax => Duration::MAX,
                    };
                    net.set_param("deadline_len", dur).unwrap();
                }
                DeadlineOp::SetWaitOk(ok) => {
                    net.set_param("wait_ok", ok).unwrap();
                    audit.mark_wait_failed(wait_fn_t, !ok);
                }
                DeadlineOp::QueueInlineOutcome(out) => {
                    inline_outcomes
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push_back(out);
                }
                DeadlineOp::FireNamed(idx) => {
                    let t = transitions[idx % transitions.len()];
                    if let Ok(Some(f)) = net.fire_with(t, ROOM) {
                        audit.record_handle(f);
                    }
                }
                DeadlineOp::FireUnnamed => {
                    if let Ok(Some(f)) = net.fire_with(None, ROOM) {
                        audit.record_handle(f);
                    }
                }
                DeadlineOp::Step => {
                    if let Ok(fs) = net.step_with(ROOM) {
                        audit.record_handles(&fs);
                    }
                }
                DeadlineOp::LaunchReserved { slot } => {
                    let res = net.firings_reserved();
                    if !res.is_empty() {
                        let fid = res[slot % res.len()].firing;
                        if let Ok(f) = net.launch_with(fid, Value::None, ROOM) {
                            audit.record_handle(f);
                        }
                    }
                }
                DeadlineOp::CancelByTransition => {
                    let res_ids: BTreeSet<u64> = net
                        .firings_reserved()
                        .into_iter()
                        .filter(|r| r.transition == reserved_t)
                        .map(|r| r.firing.get())
                        .collect();
                    let res = net.cancel(reserved_t);
                    if res_ids.is_empty() {
                        prop_assert!(matches!(res, Err(NetError::NotReserved(_))));
                    } else if let Ok(f) = res {
                        prop_assert!(res_ids.contains(&f.id().get()));
                        audit.record_handle(f);
                    }
                }
                DeadlineOp::CancelByFiringId { slot } => {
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
                DeadlineOp::ReleaseGate {
                    slot,
                    succeed,
                    timing,
                    catch_up_after,
                } => {
                    let in_flight = net.firings_in_flight();
                    let active_ids: BTreeSet<u64> =
                        in_flight.iter().map(|f| f.firing.get()).collect();
                    if !active_ids.is_empty() {
                        // Optionally adjust time right before releasing the
                        // gated transition function.
                        match timing {
                            ReleaseTiming::Immediately => {}
                            ReleaseTiming::MoveRealTimeBeforeLimit => {
                                hand.move_on(Duration::from_millis(300));
                            }
                            ReleaseTiming::AdvanceToDeadline => {
                                if let Some(d) = in_flight.iter().filter_map(|f| f.deadline_at).min()
                                {
                                    let _ = net.advance_to(d);
                                }
                            }
                            ReleaseTiming::MoveRealTimePastLimit => {
                                hand.move_on(Duration::from_millis(3_000));
                            }
                        }
                        let action = if succeed {
                            GatedAction::Succeed
                        } else {
                            GatedAction::Fail
                        };
                        if hub
                            .release_matching(slot, action, |fid| active_ids.contains(&fid.get()))
                            .is_some()
                        {
                            returns.next();
                            if catch_up_after {
                                let sweep = (net.now(), hand.elapsed());
                                ended_returns = Some(net.catch_up());
                                swept_at = Some(sweep);
                            }
                        }
                    }
                }
                DeadlineOp::ReleaseAbandoned { catch_up_after } => {
                    let abandoned_ids: BTreeSet<u64> =
                        net.abandoned().into_iter().map(|a| a.firing.get()).collect();
                    let released = hub.release_all_matching(GatedAction::Fail, |fid| {
                        abandoned_ids.contains(&fid.get())
                    });
                    if released > 0 {
                        returns.take(released);
                        if catch_up_after {
                            let sweep = (net.now(), hand.elapsed());
                            ended_returns = Some(net.catch_up());
                            swept_at = Some(sweep);
                        }
                    }
                }
                DeadlineOp::CatchUp => {
                    let sweep = (net.now(), hand.elapsed());
                    ended_returns = Some(net.catch_up());
                    swept_at = Some(sweep);
                }
                DeadlineOp::CancelInFlight => {
                    let ended = net.cancel_in_flight();
                    prop_assert!(
                        net.firings_in_flight().is_empty()
                            && net.firings_reserved().is_empty()
                            && net.firings_between_tries().is_empty()
                    );
                    ended_returns = Some(ended);
                }
                DeadlineOp::SwitchToggle { trans, on } => {
                    let t = transitions[trans % transitions.len()];
                    if on {
                        net.switch_on(t).unwrap();
                    } else {
                        net.switch_off(t).unwrap();
                    }
                }
                DeadlineOp::TryPut { place, val } => {
                    let p = places[place % 2];
                    let _ = net.try_put(p, val);
                }
                DeadlineOp::Remove { place, slot } => {
                    let p = places[place % 2];
                    let toks: Vec<TokenId> = net.tokens(p.id()).map(|(id, _)| id).collect();
                    if !toks.is_empty() {
                        let _ = net.remove(p.id(), toks[slot % toks.len()]);
                    }
                }
            }

            audit.check(
                &mut net,
                &hand,
                &hub,
                ended_returns.as_deref(),
                swept_at,
                &label,
            )?;
        }

        // Clean teardown: release any remaining parked threads and drain everything.
        let released = hub.release_all_matching(GatedAction::Fail, |_| true);
        if released > 0 {
            returns.take(released);
        }
        let final_cancel = net.cancel_in_flight();
        audit.check(
            &mut net,
            &hand,
            &hub,
            Some(&final_cancel),
            None,
            "deadline teardown cancel",
        )?;
        let sweep = (net.now(), hand.elapsed());
        let final_catch = net.catch_up();
        audit.check(
            &mut net,
            &hand,
            &hub,
            Some(&final_catch),
            Some(sweep),
            "deadline teardown catch_up",
        )?;
        prop_assert!(net.abandoned().is_empty());
    }
}
