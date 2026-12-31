//! Stage 5 property tests for `petritype-runner`: in-process `Owner` command
//! fuzzing against a shadow core `Net` oracle, verifying wire-vs-core state
//! agreement, structured error envelopes, still-clock wire laws, and nested
//! subnet + carried-net wire operations.
//!
//! No TCP sockets, no subprocesses, and no wall-clock sleeps: simulated time
//! runs on `ManualTime`, threaded functions pause at deterministic gates,
//! and every net enables `check_kept_answers(true)`.

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::control::{Control, Value as ControlValue};
use petritype::{
    AskFiring, Clock, Command, FiringId, FiringInfo, JsonCommand, Launch, Lent, ManualTime, Net,
    NetBuilder, NetError, Parameter, Params as NetParams, PassOn, Reach, TakeArc, Templates,
    Timing,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params, StatusCell};
use proptest::prelude::*;
use proptest::test_runner::{Config, FileFailurePersistence};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

mod every_change_of_who_holds_a_net_is_told;

use gate::{Gate, PATIENCE, Wakes};

/// Build a `ProptestConfig` honoring `PROPTEST_CASES` with file failure
/// persistence disabled so failures never dirty the working tree.
fn config(default_cases: u32) -> Config {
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

/// 2030-01-01T00:00:00.000Z — start of every simulated clock in this suite.
const START_SECS: u64 = 1_893_456_000;
const START_ISO: &str = "2030-01-01T00:00:00.000Z";
const THREADS: usize = 4;

fn start_time() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(START_SECS)
}

fn launch_cfg() -> Launch {
    Launch {
        threads: NonZeroUsize::new(THREADS),
        wait: false,
    }
}

/// Formats an instant within January 2030 as ISO-8601 `YYYY-MM-DDTHH:MM:SS.mmmZ`.
fn iso_at(t: SystemTime) -> String {
    let delta = t
        .duration_since(start_time())
        .expect("instant is at or after 2030-01-01T00:00:00.000Z");
    let total_ms = delta.as_millis();
    let ms = total_ms % 1000;
    let total_s = total_ms / 1000;
    let s = total_s % 60;
    let m = (total_s / 60) % 60;
    let h = (total_s / 3600) % 24;
    let d = 1 + (total_s / 86_400);
    assert!(d <= 31, "test clock exceeded January 2030: day {d}");
    format!("2030-01-{d:02}T{h:02}:{m:02}:{s:02}.{ms:03}Z")
}

/// Deterministic failure error for `FlakyTry`.
#[derive(Debug)]
struct TryRefused;

impl std::fmt::Display for TryRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("try refused")
    }
}

impl std::error::Error for TryRefused {}

/// Ensures every gate ever handed to a threaded transition function is
/// opened on drop so a test failure or shrink never hangs waiting for a
/// worker thread.
#[derive(Default)]
struct GateGuard {
    gates: Vec<Gate>,
}

impl GateGuard {
    fn track(&mut self, gate: Gate) {
        self.gates.push(gate);
    }
}

impl Drop for GateGuard {
    fn drop(&mut self) {
        for gate in &self.gates {
            gate.open();
        }
    }
}

/// Parses every outgoing line of an `Owner::handle` call and verifies wire
/// framing invariants:
/// - Every emitted line is valid JSON.
/// - Every notification has string `method`, object `params`, and no `id`.
/// - Exactly one final response line matches `expected_id` and carries EITHER
///   `result` OR structured `error { code, message }` (never both, never neither).
fn parse_and_check_response(
    outgoing: Vec<Outgoing>,
    expected_id: &str,
) -> Result<(Vec<Value>, Value), TestCaseError> {
    let mut lines: Vec<Value> = Vec::new();
    for item in outgoing {
        match item {
            Outgoing::Line(raw) => {
                let parsed: Value = serde_json::from_str(&raw)
                    .map_err(|e| TestCaseError::fail(format!("invalid wire JSON: {e}: {raw}")))?;
                prop_assert!(
                    parsed.is_object(),
                    "wire line must be JSON object: {:?}",
                    parsed
                );
                lines.push(parsed);
            }
            Outgoing::Exit => {
                prop_assert!(
                    false,
                    "unexpected Outgoing::Exit during non-shutdown request"
                );
            }
        }
    }
    prop_assert!(
        !lines.is_empty(),
        "request {} produced no wire response line",
        expected_id
    );
    for notif in &lines[..lines.len() - 1] {
        prop_assert!(
            notif.get("id").is_none(),
            "non-final line unexpectedly carries id: {:?}",
            notif
        );
        prop_assert!(
            notif.get("method").and_then(Value::as_str).is_some(),
            "notification missing string method: {:?}",
            notif
        );
        prop_assert!(
            notif.get("params").is_some_and(Value::is_object),
            "notification missing object params: {:?}",
            notif
        );
    }
    let response = lines.pop().unwrap();
    prop_assert_eq!(
        response.get("id").and_then(Value::as_str),
        Some(expected_id),
        "response id mismatch: {:?}",
        response
    );
    let has_result = response.get("result").is_some();
    let has_error = response.get("error").is_some();
    prop_assert!(
        has_result ^ has_error,
        "response must have exactly one of result or error: {:?}",
        response
    );
    if has_error {
        let err = &response["error"];
        prop_assert!(err.is_object(), "error must be an object: {:?}", err);
        let code = err.get("code").and_then(Value::as_str);
        prop_assert!(
            code.is_some_and(|c| !c.is_empty()),
            "error missing non-empty string code: {:?}",
            err
        );
        prop_assert!(
            err.get("message").and_then(Value::as_str).is_some(),
            "error missing string message: {:?}",
            err
        );
    }
    Ok((lines, response))
}

/// Verifies that a wire `get_state` result matches the core `Net` truth across
/// marking counts & token IDs, clock reading/rate/`next_due`, transitions'
/// enabled/firable/switched_on/degree/due/active-firing counts, and (when
/// `status` is passed for the outer net) `StatusCell` counts.
fn assert_state_agrees_with_core(
    state: &Value,
    net: &Net,
    status: Option<&StatusCell>,
    context: &str,
) -> Result<(), TestCaseError> {
    // 1. Clock reading, rate, and next_due.
    let clock = &state["clock"];
    prop_assert_eq!(
        clock["kind"].as_str(),
        Some("simulated"),
        "{}: clock kind mismatch",
        context
    );
    let expected_now = iso_at(net.now());
    prop_assert_eq!(
        clock["now"].as_str(),
        Some(expected_now.as_str()),
        "{}: clock.now mismatch",
        context
    );
    let wire_rate = clock["rate"].as_f64();
    let core_rate = net.clock_rate();
    prop_assert_eq!(
        wire_rate.is_some(),
        core_rate.is_some(),
        "{}: clock.rate presence mismatch",
        context
    );
    if let (Some(wr), Some(cr)) = (wire_rate, core_rate) {
        prop_assert!(
            (wr - cr).abs() < 1e-9,
            "{}: clock.rate mismatch: wire={} core={}",
            context,
            wr,
            cr
        );
    }
    if status.is_some() {
        let expected_next_due = net.next_due().map(iso_at);
        let wire_next_due = clock
            .get("next_due")
            .and_then(Value::as_str)
            .map(str::to_owned);
        prop_assert_eq!(
            wire_next_due,
            expected_next_due,
            "{}: clock.next_due mismatch",
            context
        );
    }

    // 2. Marking counts & ordered token IDs for ordinary places and subnet ports.
    let places_obj = state["marking"]["places"]
        .as_object()
        .ok_or_else(|| TestCaseError::fail(format!("{context}: missing marking.places")))?;

    for (pid, info) in net.places() {
        if info.subnet {
            let sub_entry = places_obj.get(info.name).ok_or_else(|| {
                TestCaseError::fail(format!("{context}: missing subnet marking {}", info.name))
            })?;
            let subnet = net.subnet(pid).expect("subnet place has subnet");
            let ports_map = sub_entry["ports"]
                .as_object()
                .ok_or_else(|| TestCaseError::fail(format!("{context}: missing subnet ports")))?;
            for (win_id, win_info) in net.places() {
                if win_info.port_of != Some(pid) {
                    continue;
                }
                let port_id = subnet.place_named(win_info.name).expect("port exists");
                let port_entry = ports_map.get(win_info.name).ok_or_else(|| {
                    TestCaseError::fail(format!(
                        "{context}: missing port {} in subnet {}",
                        win_info.name, info.name
                    ))
                })?;
                let expected_count = subnet.count(port_id);
                let expected_ids: Vec<String> = subnet
                    .tokens(port_id)
                    .map(|(tid, _)| tid.to_string())
                    .collect();
                prop_assert_eq!(
                    port_entry["count"].as_u64(),
                    Some(expected_count as u64),
                    "{}: port {}.{} count mismatch (window {:?})",
                    context,
                    info.name,
                    win_info.name,
                    win_id
                );
                let wire_ids: Vec<String> = port_entry["tokens"]
                    .as_array()
                    .expect("port tokens array")
                    .iter()
                    .map(|t| t["id"].as_str().expect("token id").to_owned())
                    .collect();
                prop_assert_eq!(
                    wire_ids,
                    expected_ids,
                    "{}: port {}.{} token IDs mismatch",
                    context,
                    info.name,
                    win_info.name
                );
            }
            continue;
        }
        if info.port_of.is_some() {
            continue;
        }
        let entry = places_obj.get(info.name).ok_or_else(|| {
            TestCaseError::fail(format!("{context}: missing place {} in marking", info.name))
        })?;
        let expected_count = net.count(pid);
        let expected_ids: Vec<String> = net.tokens(pid).map(|(tid, _)| tid.to_string()).collect();
        prop_assert_eq!(
            entry["count"].as_u64(),
            Some(expected_count as u64),
            "{}: place {} count mismatch",
            context,
            info.name
        );
        let wire_ids: Vec<String> = entry["tokens"]
            .as_array()
            .expect("place tokens array")
            .iter()
            .map(|t| t["id"].as_str().expect("token id").to_owned())
            .collect();
        prop_assert_eq!(
            wire_ids,
            expected_ids,
            "{}: place {} token IDs mismatch",
            context,
            info.name
        );
        if info.capacity.is_some() {
            let holding = net.holding(pid);
            prop_assert_eq!(
                entry.get("out").and_then(Value::as_u64),
                Some(u64::from(holding.out)),
                "{}: place {} holding.out mismatch",
                context,
                info.name
            );
            prop_assert_eq!(
                entry.get("coming").and_then(Value::as_u64),
                Some(u64::from(holding.coming)),
                "{}: place {} holding.coming mismatch",
                context,
                info.name
            );
        }
    }

    // 3. Transition states: switched_on, enabled, firable, enabling_degree,
    //    due, and active firing counts (in_flight, reserved, between_tries).
    let in_flight_all = net.firings_in_flight();
    let reserved_all = net.firings_reserved();
    let between_all = net.firings_between_tries();

    let transitions_obj = state["transitions"]
        .as_object()
        .ok_or_else(|| TestCaseError::fail(format!("{context}: missing transitions")))?;
    for (tid, info) in net.transitions() {
        let entry = transitions_obj.get(info.name).ok_or_else(|| {
            TestCaseError::fail(format!("{context}: missing transition {}", info.name))
        })?;
        let status = net.transition_status(tid).unwrap();
        prop_assert_eq!(
            entry["switched_on"].as_bool(),
            Some(net.is_switched_on(tid)),
            "{}: {}.switched_on mismatch",
            context,
            info.name
        );
        prop_assert_eq!(
            entry["enabled"].as_bool(),
            Some(status.enabled),
            "{}: {}.enabled mismatch",
            context,
            info.name
        );
        prop_assert_eq!(
            entry["firable"].as_bool(),
            Some(status.firable),
            "{}: {}.firable mismatch",
            context,
            info.name
        );
        prop_assert_eq!(
            entry["enabling_degree"].as_u64(),
            Some(u64::from(status.enabling_degree)),
            "{}: {}.enabling_degree mismatch",
            context,
            info.name
        );

        let expected_in_flight = in_flight_all.iter().filter(|f| f.transition == tid).count();
        let expected_reserved = reserved_all.iter().filter(|f| f.transition == tid).count();
        let expected_between = between_all.iter().filter(|f| f.transition == tid).count();

        prop_assert_eq!(
            entry["in_flight"].as_array().map(Vec::len),
            Some(expected_in_flight),
            "{}: {}.in_flight count mismatch",
            context,
            info.name
        );
        prop_assert_eq!(
            entry["reserved"].as_array().map(Vec::len),
            Some(expected_reserved),
            "{}: {}.reserved count mismatch",
            context,
            info.name
        );
        prop_assert_eq!(
            entry["between_tries"].as_array().map(Vec::len),
            Some(expected_between),
            "{}: {}.between_tries count mismatch",
            context,
            info.name
        );

        let expected_due = status.due.map(iso_at);
        let wire_due = entry.get("due").and_then(Value::as_str).map(str::to_owned);
        prop_assert_eq!(
            wire_due,
            expected_due,
            "{}: {}.due mismatch",
            context,
            info.name
        );
    }

    // 4. Tree-wide in-flight summary in `StatusCell` (outer net) & abandoned list.
    if let Some(cell) = status {
        let summary = net.in_flight_summary();
        let live = cell.lock().unwrap().clone();
        prop_assert_eq!(
            live.reserved,
            summary.reserved,
            "{}: status.reserved mismatch",
            context
        );
        prop_assert_eq!(
            live.in_flight,
            summary.in_flight,
            "{}: status.in_flight mismatch",
            context
        );
        prop_assert_eq!(
            live.between_tries,
            summary.between_tries,
            "{}: status.between_tries mismatch",
            context
        );
        prop_assert_eq!(
            live.abandoned,
            summary.abandoned,
            "{}: status.abandoned mismatch",
            context
        );
        prop_assert_eq!(
            state["abandoned"].as_array().map(Vec::len),
            Some(net.abandoned().len()),
            "{}: state.abandoned count mismatch",
            context
        );
    }

    Ok(())
}

// =============================================================================
// Property A: flat net with timing, params, reserved, tries, limits, threaded
// =============================================================================

/// Builds the Property A test net on `hand` and `slow_gate` with
/// `check_kept_answers(true)` enabled.
fn build_workbench_net(hand: &ManualTime, slow_gate: Gate) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    b.exposed();

    b.param("delay", Duration::from_secs(10));
    b.param("retry_wait", Duration::from_secs(5));
    b.param("bonus", 1_u32);

    let inbox = b.place::<u32>("Inbox");
    let mid = b.place::<u32>("Mid");
    let done = b.place::<u32>("Done");
    let wait_in = b.place::<u32>("WaitIn");
    let try_in = b.place::<u32>("TryIn");
    let slow_in = b.place::<u32>("SlowIn");

    for p in [inbox, mid, done, wait_in, try_in, slow_in] {
        b.serializable(p);
    }
    for p in [inbox, done, wait_in, try_in, slow_in] {
        b.port(p);
    }

    b.capacity(inbox, 4);
    b.minimum(inbox, 1);
    b.capacity(mid, 3);
    b.capacity(done, 12);
    b.capacity(wait_in, 4);
    b.capacity(try_in, 4);
    b.capacity(slow_in, 4);

    b.seed(inbox, [10, 20]);
    b.seed(wait_in, [1]);
    b.seed(try_in, [1]);
    b.seed(slow_in, [1]);

    // 1. Timed parameterized transition subject to Inbox minimum(1) and Mid capacity(3).
    b.transition(
        "TimedMove",
        (
            TakeArc::new(inbox).named("in"),
            petritype::Param::<u32>::named("bonus"),
        ),
        (mid.named("mid"),),
        |n: Lent<u32>, bonus: u32| (*n + bonus,),
    )
    .inline()
    .timing(Timing::after(Parameter::named("delay")));

    // 2. Untimed transition Mid -> Done.
    let fast_done = b
        .transition(
            "FastDone",
            (TakeArc::new(mid).named("mid"),),
            (done.named("done").passing_on("mid"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline()
        .id();

    // 3. Reserved transition (`waits_for_launch`): WaitIn -> Done.
    let reserve_go = b
        .transition(
            "ReserveGo",
            (TakeArc::new(wait_in).named("w"),),
            (done.named("done").passing_on("w"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .waits_for_launch()
        .inline()
        .id();

    // 4. Retrying transition (`tries(3)` + `wait_between_tries`):
    //    Deterministic per (firing_id, token_value):
    //    - v % 3 == 1: fail attempt 1, succeed attempt 2
    //    - v % 3 == 2: fail attempts 1 & 2, succeed attempt 3
    //    - v % 3 == 0: fail all 3 attempts (returns token to TryIn)
    let attempts: Arc<Mutex<HashMap<FiringId, u32>>> = Arc::new(Mutex::new(HashMap::new()));
    b.transition(
        "FlakyTry",
        (TakeArc::new(try_in).named("t"), AskFiring),
        (done.named("done"),),
        move |v: Lent<u32>, firing: FiringInfo| -> Result<(u32,), TryRefused> {
            let mut map = attempts.lock().unwrap();
            let count = map.entry(firing.id()).or_insert(0);
            *count += 1;
            let needed = match *v % 3 {
                1 => 2,
                2 => 3,
                _ => 4,
            };
            if *count >= needed {
                Ok((*v + 100,))
            } else {
                Err(TryRefused)
            }
        },
    )
    .inline()
    .tries(3)
    .wait_between_tries(Timing::after(Parameter::named("retry_wait")));

    // 5. Threaded gated transition with a net-time deadline (20s) and long
    //    real-time limit so simulated clock advances test deadline expiry.
    b.transition(
        "SlowWork",
        (TakeArc::new(slow_in).named("s"),),
        (done.named("done").passing_on("s"),),
        move |n: Lent<u32>| {
            slow_gate.pass();
            (n.pass_on(),)
        },
    )
    .real_time_limit(Duration::from_secs(3_600))
    .net_time_deadline(Timing::after(Duration::from_secs(20)));

    // Controls: take oldest token from Done, fire FastDone, launch/cancel ReserveGo.
    let done_id = done.id();
    b.control(Control::button("take_done", "Take Done", move |_, net| {
        if let Some((tid, _)) = net.tokens(done_id).next() {
            Ok(Some(Command::Remove {
                place: done_id,
                token: tid,
                net: Some(net.id()),
            }))
        } else {
            Ok(None)
        }
    }));
    b.control(Control::fire("fire_fast", "Fire Fast", fast_done));
    b.control(Control::launch("launch_res", "Launch Res", reserve_go));
    b.control(Control::cancel("cancel_res", "Cancel Res", reserve_go));

    let mut net = b.build()?;
    net.check_kept_answers(true);
    Ok(net)
}

const WORKBENCH_TRANSITIONS: [&str; 5] =
    ["TimedMove", "FastDone", "ReserveGo", "FlakyTry", "SlowWork"];
const WORKBENCH_PLACES: [&str; 6] = ["Inbox", "Mid", "Done", "WaitIn", "TryIn", "SlowIn"];

#[derive(Debug, Clone)]
enum WorkbenchOp {
    GetState,
    FireNamed(usize),
    FireChoice,
    Step,
    LaunchByTransition,
    LaunchByFiring(u64),
    CancelByTransition,
    CancelByFiring(u64),
    TickCatchUp,
    ReleaseSlowOne,
    Reset,
    AdvanceNext,
    AdvanceZeroBy,
    AdvanceZeroToNow,
    AdvanceBy(u32),
    AdvanceToDelta(i32),
    SetClockRate(u8),
    MoveRealTimeMs(u64),
    SetParamDelay(u32),
    SetParamRetryWait(u32),
    SetParamBonus(u32),
    Inject { place: usize, value: u32 },
    TakeViaControl,
    Switch { transition: usize, on: bool },
    InvalidRequest(u8),
}

fn arb_workbench_op() -> impl Strategy<Value = WorkbenchOp> {
    prop_oneof![
        2 => Just(WorkbenchOp::GetState),
        5 => (0usize..5).prop_map(WorkbenchOp::FireNamed),
        3 => Just(WorkbenchOp::FireChoice),
        3 => Just(WorkbenchOp::Step),
        3 => Just(WorkbenchOp::LaunchByTransition),
        2 => (0u64..8).prop_map(WorkbenchOp::LaunchByFiring),
        2 => Just(WorkbenchOp::CancelByTransition),
        2 => (0u64..8).prop_map(WorkbenchOp::CancelByFiring),
        3 => Just(WorkbenchOp::TickCatchUp),
        3 => Just(WorkbenchOp::ReleaseSlowOne),
        1 => Just(WorkbenchOp::Reset),
        4 => Just(WorkbenchOp::AdvanceNext),
        3 => Just(WorkbenchOp::AdvanceZeroBy),
        3 => Just(WorkbenchOp::AdvanceZeroToNow),
        4 => prop_oneof![Just(1u32), Just(3), Just(5), Just(10), Just(25)]
            .prop_map(WorkbenchOp::AdvanceBy),
        3 => prop_oneof![Just(-5i32), Just(0), Just(4), Just(15)]
            .prop_map(WorkbenchOp::AdvanceToDelta),
        3 => (0u8..6).prop_map(WorkbenchOp::SetClockRate),
        2 => prop_oneof![Just(500u64), Just(2_000), Just(5_000)]
            .prop_map(WorkbenchOp::MoveRealTimeMs),
        4 => prop_oneof![Just(0u32), Just(2), Just(5), Just(10), Just(20)]
            .prop_map(WorkbenchOp::SetParamDelay),
        2 => prop_oneof![Just(1u32), Just(5), Just(12)]
            .prop_map(WorkbenchOp::SetParamRetryWait),
        2 => (0u32..5).prop_map(WorkbenchOp::SetParamBonus),
        4 => (0usize..6, 0u32..9).prop_map(|(place, value)| WorkbenchOp::Inject { place, value }),
        2 => Just(WorkbenchOp::TakeViaControl),
        3 => (0usize..5, any::<bool>()).prop_map(|(transition, on)| WorkbenchOp::Switch {
            transition,
            on,
        }),
        4 => (0u8..16).prop_map(WorkbenchOp::InvalidRequest),
    ]
}

struct WorkbenchHarness {
    hand: ManualTime,
    owner: Owner,
    status: StatusCell,
    owner_wakes: Wakes,
    shadow: Net,
    shadow_wakes: mpsc::Receiver<()>,
    shadow_tx: mpsc::Sender<()>,
    /// Current generation's gates, pushed per `load`/`reset`.
    current_owner_gate: Arc<Mutex<Gate>>,
    current_shadow_gate: Gate,
    /// FIFO of `(owner_gate, shadow_gate)` for every launched `SlowWork`
    /// transition function that has not yet been released.
    held_slow: Vec<(Gate, Gate)>,
    /// `SlowWork` functions launched on the current gates, each of which
    /// has come to its gate on both sides.
    slow_launched: usize,
    gate_guard: GateGuard,
    next_id: u64,
}

impl WorkbenchHarness {
    fn new() -> Self {
        let hand = ManualTime::new(start_time());
        let status = StatusCell::default();
        let owner_gate = Gate::new();
        let shadow_gate = Gate::new();
        let mut gate_guard = GateGuard::default();
        gate_guard.track(owner_gate.clone());
        gate_guard.track(shadow_gate.clone());

        let current_owner_gate = Arc::new(Mutex::new(owner_gate));
        let gate_slot = Arc::clone(&current_owner_gate);
        let factory_hand = hand.clone();
        let entry = NetEntry::new("workbench", move |_: &Params| {
            let g = gate_slot.lock().unwrap().clone();
            build_workbench_net(&factory_hand, g)
        });

        let mut owner = Owner::new(vec![entry], Arc::clone(&status), Duration::from_secs(30));
        let owner_wakes = Wakes::of(&mut owner);

        let (shadow_tx, shadow_wakes) = mpsc::channel();
        let mut shadow =
            build_workbench_net(&hand, shadow_gate.clone()).expect("shadow net builds");
        shadow
            .set_clock(Clock::simulated(start_time()))
            .expect("set simulated clock");
        let tx_clone = shadow_tx.clone();
        shadow.wake_on_return(move || {
            let _ = tx_clone.send(());
        });

        let mut h = Self {
            hand,
            owner,
            status,
            owner_wakes,
            shadow,
            shadow_wakes,
            shadow_tx,
            current_owner_gate,
            current_shadow_gate: shadow_gate,
            held_slow: Vec::new(),
            slow_launched: 0,
            gate_guard,
            next_id: 0,
        };
        let resp = h
            .send(
                "load",
                json!({
                    "net": "workbench",
                    "threads": THREADS,
                    "clock": {"kind": "simulated", "start": START_ISO}
                }),
            )
            .expect("load succeeds");
        assert_eq!(resp["result"]["status"], "loaded");
        h
    }

    fn send(&mut self, method: &str, params: Value) -> Result<Value, TestCaseError> {
        self.next_id += 1;
        let id = self.next_id.to_string();
        let out = self.owner.handle(Input::Request(Request {
            id: id.clone(),
            method: method.to_owned(),
            params,
        }));
        let (_, response) = parse_and_check_response(out, &id)?;
        Ok(response)
    }

    fn state(&mut self) -> Result<Value, TestCaseError> {
        let resp = self.send("get_state", json!({}))?;
        prop_assert!(resp.get("result").is_some(), "get_state failed: {:?}", resp);
        Ok(resp["result"].clone())
    }

    /// Holds each `SlowWork` transition function launched since `before`
    /// was counted, and waits until it has come to its gate on both sides.
    /// A firing that ends before its thread has called its function
    /// abandons it uncalled, and whether it was called is decided on its
    /// own thread: without the wait, a reset or a passed deadline could
    /// leave it called on one side and not the other.
    fn record_slow_launches(&mut self, before: usize) {
        let after = self
            .shadow
            .firings_in_flight()
            .into_iter()
            .filter(|f| {
                self.shadow
                    .transition_named("SlowWork")
                    .is_some_and(|tid| f.transition == tid)
            })
            .count();
        for _ in before..after {
            let og = self.current_owner_gate.lock().unwrap().clone();
            let sg = self.current_shadow_gate.clone();
            self.slow_launched += 1;
            og.arrivals(self.slow_launched);
            sg.arrivals(self.slow_launched);
            self.held_slow.push((og, sg));
        }
    }

    fn slow_in_flight_count(&self) -> usize {
        let slow_id = self.shadow.transition_named("SlowWork").unwrap();
        self.shadow
            .firings_in_flight()
            .into_iter()
            .filter(|f| f.transition == slow_id)
            .count()
    }

    fn execute(&mut self, op: WorkbenchOp, step_idx: usize) -> Result<(), TestCaseError> {
        let ctx = format!("step {step_idx} ({op:?})");
        match op {
            WorkbenchOp::GetState => {
                let state = self.state()?;
                assert_state_agrees_with_core(&state, &self.shadow, Some(&self.status), &ctx)?;
                // Also probe `get_place_tokens` and `get_log` for valid JSON envelopes.
                let pt = self.send("get_place_tokens", json!({"place": "Inbox", "limit": 10}))?;
                prop_assert!(pt.get("result").is_some());
                let log = self.send("get_log", json!({"limit": 10}))?;
                prop_assert!(log.get("result").is_some());
            }
            WorkbenchOp::FireNamed(idx) => {
                let name = WORKBENCH_TRANSITIONS[idx];
                let tid = self.shadow.transition_named(name).unwrap();
                let before_slow = self.slow_in_flight_count();
                let resp = self.send("fire", json!({"transition": name}))?;
                let core_res = self.shadow.fire_with(tid, launch_cfg());
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: fire {} agreement failed: wire={:?} core={:?}",
                    ctx,
                    name,
                    resp,
                    core_res.err()
                );
                self.record_slow_launches(before_slow);
            }
            WorkbenchOp::FireChoice => {
                let before_slow = self.slow_in_flight_count();
                let resp = self.send("fire", json!({}))?;
                let core_res = self.shadow.fire_with(None, launch_cfg());
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: unnamed fire agreement failed: wire={:?} core={:?}",
                    ctx,
                    resp,
                    core_res.err()
                );
                self.record_slow_launches(before_slow);
            }
            WorkbenchOp::Step => {
                let before_slow = self.slow_in_flight_count();
                let resp = self.send("step", json!({}))?;
                let core_res = self.shadow.step_with(launch_cfg());
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: step agreement failed: wire={:?} core={:?}",
                    ctx,
                    resp,
                    core_res.err()
                );
                self.record_slow_launches(before_slow);
            }
            WorkbenchOp::LaunchByTransition => {
                let tid = self.shadow.transition_named("ReserveGo").unwrap();
                let resp = self.send("launch", json!({"transition": "ReserveGo"}))?;
                let core_res = self
                    .shadow
                    .launch_with(tid, ControlValue::None, launch_cfg());
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: launch by transition failed: wire={:?} core={:?}",
                    ctx,
                    resp,
                    core_res.err()
                );
            }
            WorkbenchOp::LaunchByFiring(raw_fid) => {
                // Pick an actual reserved firing id half the time, or raw_fid to test not_reserved.
                let fid = self
                    .shadow
                    .firings_reserved()
                    .first()
                    .map(|r| r.firing.get())
                    .filter(|_| raw_fid % 2 == 0)
                    .unwrap_or(raw_fid.saturating_add(1));
                let resp = self.send("launch", json!({"firing": fid}))?;
                let core_res =
                    self.shadow
                        .launch_with(FiringId::new(fid), ControlValue::None, launch_cfg());
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: launch by firing {} failed: wire={:?} core={:?}",
                    ctx,
                    fid,
                    resp,
                    core_res.err()
                );
            }
            WorkbenchOp::CancelByTransition => {
                let tid = self.shadow.transition_named("ReserveGo").unwrap();
                let resp = self.send("cancel", json!({"transition": "ReserveGo"}))?;
                let core_res = self.shadow.cancel(tid);
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: cancel by transition failed: wire={:?} core={:?}",
                    ctx,
                    resp,
                    core_res.err()
                );
            }
            WorkbenchOp::CancelByFiring(raw_fid) => {
                let fid = self
                    .shadow
                    .firings_reserved()
                    .first()
                    .map(|r| r.firing.get())
                    .filter(|_| raw_fid % 2 == 0)
                    .unwrap_or(raw_fid.saturating_add(1));
                let resp = self.send("cancel", json!({"firing": fid}))?;
                let core_res = self.shadow.cancel(FiringId::new(fid));
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: cancel by firing {} failed: wire={:?} core={:?}",
                    ctx,
                    fid,
                    resp,
                    core_res.err()
                );
            }
            WorkbenchOp::TickCatchUp => {
                let _ = self.owner.handle(Input::Tick);
                let _ = self.shadow.catch_up().unwrap();
            }
            WorkbenchOp::ReleaseSlowOne => {
                if !self.held_slow.is_empty() {
                    let (og, sg) = self.held_slow.remove(0);
                    og.let_one();
                    self.owner_wakes.take(1);
                    let _ = self.owner.handle(Input::Returned);

                    sg.let_one();
                    self.shadow_wakes
                        .recv_timeout(PATIENCE)
                        .expect("shadow function returns");
                    let _ = self.shadow.catch_up().unwrap();
                }
            }
            WorkbenchOp::Reset => {
                // Prepare a fresh gate for the new generation so old abandoned
                // threads remain tracked cleanly in `held_slow`.
                let new_owner_gate = Gate::new();
                let new_shadow_gate = Gate::new();
                self.gate_guard.track(new_owner_gate.clone());
                self.gate_guard.track(new_shadow_gate.clone());
                *self.current_owner_gate.lock().unwrap() = new_owner_gate;
                self.current_shadow_gate = new_shadow_gate.clone();
                self.slow_launched = 0;

                let resp = self.send("reset", json!({}))?;
                prop_assert_eq!(
                    resp["result"]["status"].as_str(),
                    Some("reset"),
                    "{}: reset failed: {:?}",
                    ctx,
                    resp
                );

                // Mirror `Owner::reset` on shadow: catch_up, cancel_in_flight,
                // rebuild fresh net at START_ISO, continue firing ids & abandoned.
                let _ = self.shadow.catch_up().unwrap();
                let _ = self.shadow.cancel_in_flight();
                let mut rebuilt =
                    build_workbench_net(&self.hand, new_shadow_gate).expect("shadow rebuilds");
                rebuilt
                    .set_clock(Clock::simulated(start_time()))
                    .expect("set simulated clock");
                rebuilt.continue_firing_ids(&self.shadow);
                rebuilt.continue_abandoned(&self.shadow);
                let tx_clone = self.shadow_tx.clone();
                rebuilt.wake_on_return(move || {
                    let _ = tx_clone.send(());
                });
                self.shadow = rebuilt;
            }
            WorkbenchOp::AdvanceNext => {
                let before_now = self.shadow.now();
                let next_due = self.shadow.next_due();
                let is_still = self.shadow.clock_rate() == Some(0.0);
                let resp = self.send("advance", json!({}))?;
                let core_res = self.shadow.advance();
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: advance {{}} mismatch: wire={:?} core={:?}",
                    ctx,
                    resp,
                    core_res
                );
                if is_still
                    && let Some(due) = next_due
                    && due <= before_now
                {
                    prop_assert_eq!(
                        resp["error"]["code"].as_str(),
                        Some("due_first"),
                        "{}: still-clock advance {{}} with due <= now must return due_first: {:?}",
                        ctx,
                        resp
                    );
                    prop_assert_eq!(self.shadow.now(), before_now);
                }
            }
            WorkbenchOp::AdvanceZeroBy => {
                let before_now = self.shadow.now();
                let resp = self.send("advance", json!({"by": 0}))?;
                let core_res = self.shadow.advance_by(Duration::ZERO);
                // Still-clock law: advance {by: 0} ALWAYS succeeds, even when due < now.
                prop_assert!(
                    resp.get("result").is_some(),
                    "{}: advance {{by: 0}} must always succeed: {:?}",
                    ctx,
                    resp
                );
                prop_assert!(core_res.is_ok());
                let expected_now = iso_at(before_now);
                prop_assert_eq!(
                    resp["result"]["now"].as_str(),
                    Some(expected_now.as_str()),
                    "{}: advance {{by: 0}} must not move clock",
                    ctx
                );
            }
            WorkbenchOp::AdvanceZeroToNow => {
                let before_now = self.shadow.now();
                let now_iso = iso_at(before_now);
                let resp = self.send("advance", json!({"to": now_iso}))?;
                let core_res = self.shadow.advance_to(before_now);
                // Still-clock law: advance {to: now} ALWAYS succeeds, even when due < now.
                prop_assert!(
                    resp.get("result").is_some(),
                    "{}: advance {{to: now}} must always succeed: {:?}",
                    ctx,
                    resp
                );
                prop_assert!(core_res.is_ok());
                prop_assert_eq!(
                    resp["result"]["now"].as_str(),
                    Some(now_iso.as_str()),
                    "{}: advance {{to: now}} must not move clock",
                    ctx
                );
            }
            WorkbenchOp::AdvanceBy(secs) => {
                let before_now = self.shadow.now();
                let next_due = self.shadow.next_due();
                let is_still = self.shadow.clock_rate() == Some(0.0);
                let delta = Duration::from_secs(u64::from(secs));
                let target = before_now + delta;
                let resp = self.send("advance", json!({"by": secs}))?;
                let core_res = self.shadow.advance_by(delta);
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: advance {{by: {}}} mismatch: wire={:?} core={:?}",
                    ctx,
                    secs,
                    resp,
                    core_res
                );
                // Still-clock law: positive advance past due (or when due <= now)
                // MUST return `due_first` without moving the clock.
                if is_still
                    && let Some(due) = next_due
                    && (due <= before_now || target > due)
                {
                    prop_assert_eq!(
                        resp["error"]["code"].as_str(),
                        Some("due_first"),
                        "{}: still-clock positive advance past due must return due_first: {:?}",
                        ctx,
                        resp
                    );
                    prop_assert_eq!(self.shadow.now(), before_now);
                }
            }
            WorkbenchOp::AdvanceToDelta(delta_s) => {
                let before_now = self.shadow.now();
                let next_due = self.shadow.next_due();
                let is_still = self.shadow.clock_rate() == Some(0.0);
                let target = if delta_s >= 0 {
                    before_now + Duration::from_secs(delta_s as u64)
                } else {
                    before_now
                        .checked_sub(Duration::from_secs(delta_s.unsigned_abs() as u64))
                        .unwrap_or(start_time())
                        .max(start_time())
                };
                let target_iso = iso_at(target);
                let resp = self.send("advance", json!({"to": target_iso}))?;
                let core_res = self.shadow.advance_to(target);
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: advance {{to: {}}} mismatch: wire={:?} core={:?}",
                    ctx,
                    target_iso,
                    resp,
                    core_res
                );
                if is_still
                    && target > before_now
                    && let Some(due) = next_due
                    && (due <= before_now || target > due)
                {
                    prop_assert_eq!(
                        resp["error"]["code"].as_str(),
                        Some("due_first"),
                        "{}: still-clock advance_to past due must return due_first: {:?}",
                        ctx,
                        resp
                    );
                    prop_assert_eq!(self.shadow.now(), before_now);
                }
            }
            WorkbenchOp::SetClockRate(choice) => {
                let rate_val: Value = match choice {
                    0 => json!(0),
                    1 => json!(0.5),
                    2 => json!(1),
                    3 => json!(2.0),
                    4 => json!(-1.0),   // invalid negative rate
                    _ => json!("fast"), // invalid non-numeric rate
                };
                let resp = self.send("set_clock_rate", json!({"rate": rate_val}))?;
                match rate_val.as_f64() {
                    Some(r) => {
                        let core_res = self.shadow.set_clock_rate(r);
                        prop_assert_eq!(
                            resp.get("result").is_some(),
                            core_res.is_ok(),
                            "{}: set_clock_rate({}) mismatch: wire={:?} core={:?}",
                            ctx,
                            r,
                            resp,
                            core_res
                        );
                    }
                    None => {
                        prop_assert_eq!(resp["error"]["code"].as_str(), Some("invalid_params"));
                    }
                }
            }
            WorkbenchOp::MoveRealTimeMs(ms) => {
                self.hand.move_on(Duration::from_millis(ms));
                let _ = self.owner.handle(Input::Tick);
                let _ = self.shadow.catch_up().unwrap();
            }
            WorkbenchOp::SetParamDelay(secs) => {
                let resp = self.send("set_param", json!({"param": "delay", "value": secs}))?;
                let core_res = self.shadow.apply_json(JsonCommand::SetParam {
                    param: "delay".to_owned(),
                    value: json!(secs),
                });
                prop_assert_eq!(resp.get("result").is_some(), core_res.is_ok());
            }
            WorkbenchOp::SetParamRetryWait(secs) => {
                let resp = self.send("set_param", json!({"param": "retry_wait", "value": secs}))?;
                let core_res = self.shadow.apply_json(JsonCommand::SetParam {
                    param: "retry_wait".to_owned(),
                    value: json!(secs),
                });
                prop_assert_eq!(resp.get("result").is_some(), core_res.is_ok());
            }
            WorkbenchOp::SetParamBonus(val) => {
                let resp = self.send("set_param", json!({"param": "bonus", "value": val}))?;
                let core_res = self.shadow.apply_json(JsonCommand::SetParam {
                    param: "bonus".to_owned(),
                    value: json!(val),
                });
                prop_assert_eq!(resp.get("result").is_some(), core_res.is_ok());
            }
            WorkbenchOp::Inject { place, value } => {
                let place_name = WORKBENCH_PLACES[place];
                let resp = self.send("inject", json!({"place": place_name, "token": value}))?;
                let core_res = self.shadow.apply_json(JsonCommand::Extend {
                    place: place_name.to_owned(),
                    tokens: vec![json!(value)],
                });
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: inject({}, {}) mismatch: wire={:?} core={:?}",
                    ctx,
                    place_name,
                    value,
                    resp,
                    core_res
                );
            }
            WorkbenchOp::TakeViaControl => {
                let resp = self.send("press", json!({"control": "take_done"}))?;
                let core_res =
                    self.shadow
                        .press_with("take_done", ControlValue::None, launch_cfg());
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: press take_done mismatch: wire={:?} core={:?}",
                    ctx,
                    resp,
                    core_res
                );
            }
            WorkbenchOp::Switch { transition, on } => {
                let name = WORKBENCH_TRANSITIONS[transition];
                let method = if on { "switch_on" } else { "switch_off" };
                let resp = self.send(method, json!({"transition": name}))?;
                let cmd = if on {
                    JsonCommand::SwitchOn {
                        transition: name.to_owned(),
                    }
                } else {
                    JsonCommand::SwitchOff {
                        transition: name.to_owned(),
                    }
                };
                let core_res = self.shadow.apply_json(cmd);
                prop_assert_eq!(resp.get("result").is_some(), core_res.is_ok());
            }
            WorkbenchOp::InvalidRequest(kind) => {
                let (method, params, expected_code) = match kind {
                    0 => ("state", json!({}), "unknown_method"),
                    1 => ("catch_up", json!({}), "unknown_method"),
                    2 => ("cancel_in_flight", json!({}), "unknown_method"),
                    3 => ("take", json!({"place": "Done"}), "unknown_method"),
                    4 => (
                        "switch",
                        json!({"transition": "FastDone"}),
                        "unknown_method",
                    ),
                    5 => ("get_state", json!([1, 2, 3]), "invalid_params"),
                    6 => (
                        "advance",
                        json!({"to": START_ISO, "by": 1}),
                        "invalid_params",
                    ),
                    7 => ("advance", json!({"by": -3}), "invalid_params"),
                    8 => ("advance", json!({"to": "not-an-instant"}), "invalid_params"),
                    9 => (
                        "set_param",
                        json!({"transition": "TimedMove", "param": "delay", "value": 5}),
                        "invalid_params",
                    ),
                    10 => (
                        "set_param",
                        json!({"param": "delay", "value": "ten"}),
                        "invalid_params",
                    ),
                    11 => (
                        "launch",
                        json!({"transition": "ReserveGo", "firing": 1}),
                        "invalid_params",
                    ),
                    12 => ("launch", json!({}), "invalid_params"),
                    13 => (
                        "fire",
                        json!({"transition": "NoSuchTransition"}),
                        "unknown_transition",
                    ),
                    14 => (
                        "inject",
                        json!({"place": "NoSuchPlace", "token": 1}),
                        "unknown_place",
                    ),
                    _ => (
                        "inject",
                        json!({"place": "Inbox", "token": "wrong-type"}),
                        "invalid_token",
                    ),
                };
                let resp = self.send(method, params)?;
                // A call that names no transition of the net is one on it all
                // the same, and catches it up first (`rules/firing.md` 2).
                if expected_code == "unknown_transition" {
                    let caught = self.shadow.catch_up();
                    prop_assert!(caught.is_ok(), "{}: catching up: {:?}", ctx, caught);
                }
                prop_assert_eq!(
                    resp["error"]["code"].as_str(),
                    Some(expected_code),
                    "{}: invalid request ({}) unexpected response: {:?}",
                    ctx,
                    method,
                    resp
                );
            }
        }

        // Verify wire state matches core Net truth after EVERY single command.
        let state = self.state()?;
        assert_state_agrees_with_core(&state, &self.shadow, Some(&self.status), &ctx)?;
        Ok(())
    }
}

// =============================================================================
// Property B: nested subnet (with port windows) + carried-net token place
// =============================================================================

fn bay_templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Bay", |_: &NetParams| {
        let mut b = NetBuilder::new();
        b.exposed();
        let cargo = b.place::<u32>("Cargo");
        let packed = b.place::<u32>("Packed");
        b.serializable(cargo);
        b.serializable(packed);
        b.port(cargo);
        b.capacity(cargo, 3);
        b.capacity(packed, 10);
        b.transition(
            "Pack",
            (TakeArc::new(cargo).named("c"),),
            (packed.named("p").passing_on("c"),),
            |c: Lent<u32>| (c.pass_on(),),
        )
        .inline();
        let mut net = b.build()?;
        net.check_kept_answers(true);
        Ok::<Net, petritype::BuildError>(net)
    });
    templates
}

fn build_nested_net(hand: &ManualTime) -> Result<Net, LoadError> {
    let templates = bay_templates();
    let bay = templates
        .build("Bay", &NetParams::new())
        .map_err(|e| LoadError::Other(e.to_string()))?;

    // Subnet `Chamber` with ports `Entry` and `Exit`, timed `Process`, and
    // reserved `HoldInner`.
    let mut sub = NetBuilder::new();
    sub.exposed();
    let entry = sub.place::<u32>("Entry");
    let exit = sub.place::<u32>("Exit");
    let inner_log = sub.place::<u32>("InnerLog");
    for p in [entry, exit, inner_log] {
        sub.serializable(p);
    }
    sub.port(entry);
    sub.port(exit);
    sub.capacity(entry, 4);
    sub.capacity(exit, 4);
    sub.capacity(inner_log, 12);
    sub.transition(
        "Process",
        (TakeArc::new(entry).named("e"),),
        (exit.named("x").passing_on("e"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .inline()
    .timing(Timing::after(Duration::from_secs(5)));
    sub.transition(
        "HoldInner",
        (TakeArc::new(entry).named("e"),),
        (inner_log.named("l").passing_on("e"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .waits_for_launch()
    .inline();
    let mut chamber_net = sub.build()?;
    chamber_net.check_kept_answers(true);

    // Outer net holding `Chamber` subnet + `Fleet` carried-net place.
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    b.exposed();
    b.templates(&templates);
    b.param("outer_delay", Duration::from_secs(8));

    let outer_in = b.place::<u32>("OuterIn");
    let outer_out = b.place::<u32>("OuterOut");
    let chamber = b.subnet_place("Chamber", chamber_net);
    let win_entry = b.port_of::<u32>(chamber, "Entry");
    let win_exit = b.port_of::<u32>(chamber, "Exit");
    let fleet = b.place_nested::<Net>("Fleet");

    b.serializable(outer_in);
    b.serializable(outer_out);
    b.serializable(fleet);
    b.port(outer_in);
    b.capacity(outer_in, 6);
    b.capacity(outer_out, 12);
    b.seed(outer_in, [1, 2]);
    b.seed(fleet, [bay]);

    // SendIn: timed outer -> Chamber.Entry port.
    b.transition(
        "SendIn",
        (TakeArc::new(outer_in).named("in"),),
        (win_entry.named("entry").passing_on("in"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .inline()
    .timing(Timing::after(Parameter::named("outer_delay")));

    // PullOut: untimed Chamber.Exit port -> OuterOut.
    b.transition(
        "PullOut",
        (TakeArc::new(win_exit).named("exit"),),
        (outer_out.named("out").passing_on("exit"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .inline();

    // LoadBay: reaches into carried Bay's `Cargo` port and moves an OuterIn token there.
    b.transition(
        "LoadBay",
        (
            TakeArc::new(outer_in).named("item"),
            TakeArc::new(fleet)
                .reaching([Reach::new("Cargo").passing_on("item")])
                .named("bay"),
        ),
        (fleet.named("bay").passing_on("bay"),),
        |item: Lent<u32>, bay: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
            let cargo = bay.place_ref::<u32>("Cargo").expect("Cargo place");
            bay.net().put_lent(cargo, item)?;
            Ok((bay.pass_on(),))
        },
    )
    .inline();

    // InspectBay: reserves the carried Bay in Fleet (tests held_by_firing!).
    b.transition(
        "InspectBay",
        (TakeArc::new(fleet).named("bay"),),
        (fleet.named("bay").passing_on("bay"),),
        |bay: Lent<Net>| (bay.pass_on(),),
    )
    .waits_for_launch()
    .inline();

    let mut net = b.build()?;
    net.check_kept_answers(true);
    Ok(net)
}

const NESTED_OUTER_TRANSITIONS: [&str; 4] = ["SendIn", "PullOut", "LoadBay", "InspectBay"];

#[derive(Debug, Clone)]
enum NestedOp {
    ReadAllStates,
    FireChoice,
    FireOuterNamed(usize),
    StepOuter,
    LaunchOuterInspect,
    CancelOuterInspect,
    LaunchSubnetHoldInner,
    CancelSubnetHoldInner,
    InjectOuterIn(u32),
    InjectSubnetPort(u32),
    InjectSubnetInner(u32),
    InjectCarriedCargo(u32),
    AdvanceNext,
    AdvanceZeroBy,
    AdvanceBy(u32),
    SetOuterDelay(u32),
    TickCatchUp,
    Reset,
    InvalidNested(u8),
}

fn arb_nested_op() -> impl Strategy<Value = NestedOp> {
    prop_oneof![
        2 => Just(NestedOp::ReadAllStates),
        5 => Just(NestedOp::FireChoice),
        4 => (0usize..4).prop_map(NestedOp::FireOuterNamed),
        3 => Just(NestedOp::StepOuter),
        2 => Just(NestedOp::LaunchOuterInspect),
        2 => Just(NestedOp::CancelOuterInspect),
        2 => Just(NestedOp::LaunchSubnetHoldInner),
        2 => Just(NestedOp::CancelSubnetHoldInner),
        3 => (1u32..20).prop_map(NestedOp::InjectOuterIn),
        3 => (1u32..20).prop_map(NestedOp::InjectSubnetPort),
        3 => (1u32..20).prop_map(NestedOp::InjectSubnetInner),
        3 => (1u32..20).prop_map(NestedOp::InjectCarriedCargo),
        4 => Just(NestedOp::AdvanceNext),
        2 => Just(NestedOp::AdvanceZeroBy),
        3 => prop_oneof![Just(2u32), Just(5), Just(10)].prop_map(NestedOp::AdvanceBy),
        3 => prop_oneof![Just(0u32), Just(3), Just(8), Just(15)].prop_map(NestedOp::SetOuterDelay),
        2 => Just(NestedOp::TickCatchUp),
        1 => Just(NestedOp::Reset),
        4 => (0u8..8).prop_map(NestedOp::InvalidNested),
    ]
}

struct NestedHarness {
    hand: ManualTime,
    owner: Owner,
    status: StatusCell,
    shadow: Net,
    /// Last observed `nested_id` of the carried `Bay` net, used to verify
    /// `held_by` reads and `held_by_firing` write refusals while `InspectBay`
    /// holds the token.
    last_bay_nested_id: Option<String>,
    next_id: u64,
}

impl NestedHarness {
    fn new() -> Self {
        let hand = ManualTime::new(start_time());
        let status = StatusCell::default();
        let factory_hand = hand.clone();
        let entry = NetEntry::new("nested", move |_: &Params| build_nested_net(&factory_hand));
        let mut owner = Owner::new(vec![entry], Arc::clone(&status), Duration::from_secs(30));
        let _wakes = Wakes::of(&mut owner);

        let mut shadow = build_nested_net(&hand).expect("shadow nested net builds");
        shadow
            .set_clock(Clock::simulated(start_time()))
            .expect("set simulated clock");

        let mut h = Self {
            hand,
            owner,
            status,
            shadow,
            last_bay_nested_id: None,
            next_id: 0,
        };
        let resp = h
            .send(
                "load",
                json!({
                    "net": "nested",
                    "threads": THREADS,
                    "clock": {"kind": "simulated", "start": START_ISO}
                }),
            )
            .expect("load nested succeeds");
        assert_eq!(resp["result"]["status"], "loaded");
        h
    }

    fn send(&mut self, method: &str, params: Value) -> Result<Value, TestCaseError> {
        self.next_id += 1;
        let id = self.next_id.to_string();
        let out = self.owner.handle(Input::Request(Request {
            id: id.clone(),
            method: method.to_owned(),
            params,
        }));
        let (_, response) = parse_and_check_response(out, &id)?;
        Ok(response)
    }

    fn chamber_path() -> Value {
        json!([{"place": "Chamber"}])
    }

    /// Returns `(token_id, path)` for the Bay token if it is currently sitting
    /// in `Fleet` (not reserved by `InspectBay`).
    fn fleet_bay_token(&self) -> Option<(petritype::TokenId, Value)> {
        let fleet = self.shadow.place_named("Fleet").unwrap();
        let (tid, _) = self.shadow.tokens(fleet).next()?;
        let path = json!([{"place": "Fleet", "token": tid.to_string(), "net": ""}]);
        Some((tid, path))
    }

    fn check_all_states(&mut self, ctx: &str) -> Result<(), TestCaseError> {
        // 1. Outer state.
        let outer_resp = self.send("get_state", json!({}))?;
        prop_assert!(
            outer_resp.get("result").is_some(),
            "{}: outer get_state failed: {:?}",
            ctx,
            outer_resp
        );
        assert_state_agrees_with_core(
            &outer_resp["result"],
            &self.shadow,
            Some(&self.status),
            &format!("{ctx} [outer]"),
        )?;

        // 2. Subnet `Chamber` state.
        let sub_resp = self.send("get_state", json!({"path": Self::chamber_path()}))?;
        prop_assert!(
            sub_resp.get("result").is_some(),
            "{}: chamber get_state failed: {:?}",
            ctx,
            sub_resp
        );
        let chamber_pid = self.shadow.place_named("Chamber").unwrap();
        let chamber_net = self.shadow.subnet(chamber_pid).expect("Chamber subnet");
        assert_state_agrees_with_core(
            &sub_resp["result"],
            chamber_net,
            None,
            &format!("{ctx} [Chamber]"),
        )?;

        // 3. Carried net `Bay` state when present in `Fleet`.
        if let Some((tid, bay_path)) = self.fleet_bay_token() {
            let bay_resp = self.send("get_state", json!({"path": bay_path}))?;
            prop_assert!(
                bay_resp.get("result").is_some(),
                "{}: bay get_state failed: {:?}",
                ctx,
                bay_resp
            );
            let fleet_pid = self.shadow.place_named("Fleet").unwrap();
            let nets = self
                .shadow
                .nested(fleet_pid, tid)
                .expect("Bay net in Fleet");
            let (_, bay_net) = nets
                .into_iter()
                .find(|(name, _)| name.is_empty())
                .expect("bare Bay net");
            assert_state_agrees_with_core(
                &bay_resp["result"],
                bay_net,
                None,
                &format!("{ctx} [Bay]"),
            )?;
            // Also verify reading the same inner net by its `nested_id`.
            let nid = bay_resp["result"]["nested_id"].as_str().unwrap().to_owned();
            self.last_bay_nested_id = Some(nid.clone());
            let by_id = self.send("get_state", json!({"nested_id": nid}))?;
            prop_assert!(by_id.get("result").is_some());
            prop_assert_eq!(
                &by_id["result"]["marking"],
                &bay_resp["result"]["marking"],
                "{}: bay get_state by nested_id differs from by path",
                ctx
            );
        } else if let Some(nid) = self.last_bay_nested_id.clone() {
            // Bay is reserved by `InspectBay`: reading by `nested_id` must
            // succeed and report `held_by` naming `InspectBay` with `reserved: true`.
            let by_id = self.send("get_state", json!({"nested_id": nid}))?;
            prop_assert!(
                by_id.get("result").is_some(),
                "{}: held bay get_state by nested_id failed: {:?}",
                ctx,
                by_id
            );
            let held_by = by_id["result"]["held_by"]
                .as_array()
                .ok_or_else(|| TestCaseError::fail(format!("{ctx}: held bay missing held_by")))?;
            prop_assert!(
                held_by.iter().any(|h| {
                    h["transition"] == "InspectBay" && h["reserved"].as_bool() == Some(true)
                }),
                "{}: held bay held_by did not list reserved InspectBay: {:?}",
                ctx,
                held_by
            );
        }

        Ok(())
    }

    fn execute(&mut self, op: NestedOp, step_idx: usize) -> Result<(), TestCaseError> {
        let ctx = format!("nested step {step_idx} ({op:?})");
        match op {
            NestedOp::ReadAllStates => {
                // Checked at the bottom of `execute`.
            }
            NestedOp::FireChoice => {
                let resp = self.send("fire", json!({}))?;
                let core_res = self.shadow.fire_with(None, launch_cfg());
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: unnamed fire mismatch: wire={:?} core={:?}",
                    ctx,
                    resp,
                    core_res.err()
                );
            }
            NestedOp::FireOuterNamed(idx) => {
                let name = NESTED_OUTER_TRANSITIONS[idx];
                let tid = self.shadow.transition_named(name).unwrap();
                let resp = self.send("fire", json!({"transition": name}))?;
                let core_res = self.shadow.fire_with(tid, launch_cfg());
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: fire {} mismatch: wire={:?} core={:?}",
                    ctx,
                    name,
                    resp,
                    core_res.err()
                );
            }
            NestedOp::StepOuter => {
                let resp = self.send("step", json!({}))?;
                let core_res = self.shadow.step_with(launch_cfg());
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: step mismatch: wire={:?} core={:?}",
                    ctx,
                    resp,
                    core_res.err()
                );
            }
            NestedOp::LaunchOuterInspect => {
                let tid = self.shadow.transition_named("InspectBay").unwrap();
                let resp = self.send("launch", json!({"transition": "InspectBay"}))?;
                let core_res = self
                    .shadow
                    .launch_with(tid, ControlValue::None, launch_cfg());
                prop_assert_eq!(resp.get("result").is_some(), core_res.is_ok());
            }
            NestedOp::CancelOuterInspect => {
                let tid = self.shadow.transition_named("InspectBay").unwrap();
                let resp = self.send("cancel", json!({"transition": "InspectBay"}))?;
                let core_res = self.shadow.cancel(tid);
                prop_assert_eq!(resp.get("result").is_some(), core_res.is_ok());
            }
            NestedOp::LaunchSubnetHoldInner => {
                let resp = self.send(
                    "launch",
                    json!({"path": Self::chamber_path(), "transition": "HoldInner"}),
                )?;
                let chamber_pid = self.shadow.place_named("Chamber").unwrap();
                let core_res = self
                    .shadow
                    .subnet_scope(chamber_pid, |sub| {
                        let tid = sub.transition_named("HoldInner").unwrap();
                        sub.launch_with(tid, ControlValue::None, Launch::WAIT)
                    })
                    .expect("Chamber subnet exists");
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: subnet launch HoldInner mismatch: wire={:?} core={:?}",
                    ctx,
                    resp,
                    core_res.err()
                );
            }
            NestedOp::CancelSubnetHoldInner => {
                let resp = self.send(
                    "cancel",
                    json!({"path": Self::chamber_path(), "transition": "HoldInner"}),
                )?;
                let chamber_pid = self.shadow.place_named("Chamber").unwrap();
                let core_res = self
                    .shadow
                    .subnet_scope(chamber_pid, |sub| {
                        let tid = sub.transition_named("HoldInner").unwrap();
                        sub.cancel(tid)
                    })
                    .expect("Chamber subnet exists");
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: subnet cancel HoldInner mismatch: wire={:?} core={:?}",
                    ctx,
                    resp,
                    core_res.err()
                );
            }
            NestedOp::InjectOuterIn(val) => {
                let resp = self.send("inject", json!({"place": "OuterIn", "token": val}))?;
                let core_res = self.shadow.apply_json(JsonCommand::Extend {
                    place: "OuterIn".to_owned(),
                    tokens: vec![json!(val)],
                });
                prop_assert_eq!(resp.get("result").is_some(), core_res.is_ok());
            }
            NestedOp::InjectSubnetPort(val) => {
                let resp = self.send(
                    "inject",
                    json!({"place": "Chamber", "port": "Entry", "token": val}),
                )?;
                let chamber_pid = self.shadow.place_named("Chamber").unwrap();
                let window_pid = self
                    .shadow
                    .places()
                    .find(|(_, info)| info.port_of == Some(chamber_pid) && info.name == "Entry")
                    .map(|(id, _)| id)
                    .unwrap();
                let net_id = self.shadow.id();
                let core_res = self.shadow.apply(Command::Extend {
                    place: window_pid,
                    tokens: vec![Box::new(val)],
                    net: Some(net_id),
                });
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: inject Chamber.Entry port mismatch: wire={:?} core={:?}",
                    ctx,
                    resp,
                    core_res.err()
                );
            }
            NestedOp::InjectSubnetInner(val) => {
                let resp = self.send(
                    "inject",
                    json!({"path": Self::chamber_path(), "place": "Entry", "token": val}),
                )?;
                let chamber_pid = self.shadow.place_named("Chamber").unwrap();
                let core_res = self
                    .shadow
                    .subnet_scope(chamber_pid, |sub| {
                        sub.apply_json(JsonCommand::Extend {
                            place: "Entry".to_owned(),
                            tokens: vec![json!(val)],
                        })
                    })
                    .expect("Chamber exists");
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: inject into Chamber path mismatch: wire={:?} core={:?}",
                    ctx,
                    resp,
                    core_res.err()
                );
            }
            NestedOp::InjectCarriedCargo(val) => {
                if let Some((tid, bay_path)) = self.fleet_bay_token() {
                    let resp = self.send(
                        "inject",
                        json!({"path": bay_path, "place": "Cargo", "token": val}),
                    )?;
                    let fleet_pid = self.shadow.place_named("Fleet").unwrap();
                    let core_res = self
                        .shadow
                        .nested_scope(fleet_pid, tid, |nets| {
                            let (_, bay) = nets
                                .iter_mut()
                                .find(|(name, _)| name.is_empty())
                                .expect("bare Bay net");
                            bay.apply_json(JsonCommand::Extend {
                                place: "Cargo".to_owned(),
                                tokens: vec![json!(val)],
                            })
                        })
                        .expect("Bay exists");
                    prop_assert_eq!(
                        resp.get("result").is_some(),
                        core_res.is_ok(),
                        "{}: inject Bay.Cargo mismatch: wire={:?} core={:?}",
                        ctx,
                        resp,
                        core_res.err()
                    );
                } else if let Some(nid) = self.last_bay_nested_id.clone() {
                    // Bay is currently reserved by `InspectBay`: injecting by
                    // `nested_id` must be refused with `held_by_firing`, after
                    // `place_full` where `Cargo` has no room.
                    let resp = self.send(
                        "inject",
                        json!({"nested_id": nid, "place": "Cargo", "token": val}),
                    )?;
                    let lead = resp["error"]["code"].as_str();
                    let held = match lead {
                        Some("place_full") => resp["error"]["data"]["also"][0]["code"].as_str(),
                        lead => lead,
                    };
                    prop_assert_eq!(
                        held,
                        Some("held_by_firing"),
                        "{}: inject into held bay must return held_by_firing: {:?}",
                        ctx,
                        resp
                    );
                }
            }
            NestedOp::AdvanceNext => {
                let resp = self.send("advance", json!({}))?;
                let core_res = self.shadow.advance();
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: advance {{}} mismatch: wire={:?} core={:?}",
                    ctx,
                    resp,
                    core_res
                );
            }
            NestedOp::AdvanceZeroBy => {
                let resp = self.send("advance", json!({"by": 0}))?;
                let core_res = self.shadow.advance_by(Duration::ZERO);
                prop_assert!(resp.get("result").is_some());
                prop_assert!(core_res.is_ok());
            }
            NestedOp::AdvanceBy(secs) => {
                let before_now = self.shadow.now();
                let next_due = self.shadow.next_due();
                let delta = Duration::from_secs(u64::from(secs));
                let resp = self.send("advance", json!({"by": secs}))?;
                let core_res = self.shadow.advance_by(delta);
                prop_assert_eq!(
                    resp.get("result").is_some(),
                    core_res.is_ok(),
                    "{}: advance {{by: {}}} mismatch: wire={:?} core={:?}",
                    ctx,
                    secs,
                    resp,
                    core_res
                );
                if let Some(due) = next_due
                    && (due <= before_now || before_now + delta > due)
                {
                    prop_assert_eq!(resp["error"]["code"].as_str(), Some("due_first"));
                }
            }
            NestedOp::SetOuterDelay(secs) => {
                let resp =
                    self.send("set_param", json!({"param": "outer_delay", "value": secs}))?;
                let core_res = self.shadow.apply_json(JsonCommand::SetParam {
                    param: "outer_delay".to_owned(),
                    value: json!(secs),
                });
                prop_assert_eq!(resp.get("result").is_some(), core_res.is_ok());
            }
            NestedOp::TickCatchUp => {
                let _ = self.owner.handle(Input::Tick);
                let _ = self.shadow.catch_up().unwrap();
            }
            NestedOp::Reset => {
                let resp = self.send("reset", json!({}))?;
                prop_assert_eq!(resp["result"]["status"].as_str(), Some("reset"));
                let _ = self.shadow.catch_up().unwrap();
                let _ = self.shadow.cancel_in_flight();
                let mut rebuilt = build_nested_net(&self.hand).expect("rebuilt nested net");
                rebuilt
                    .set_clock(Clock::simulated(start_time()))
                    .expect("set simulated clock");
                rebuilt.continue_firing_ids(&self.shadow);
                self.shadow = rebuilt;
                self.last_bay_nested_id = None;
            }
            NestedOp::InvalidNested(kind) => {
                let (method, params, expected_code) = match kind {
                    0 => (
                        "fire",
                        json!({"path": Self::chamber_path()}),
                        "invalid_params",
                    ),
                    1 => (
                        "step",
                        json!({"path": Self::chamber_path()}),
                        "invalid_params",
                    ),
                    2 => (
                        "advance",
                        json!({"path": Self::chamber_path()}),
                        "invalid_params",
                    ),
                    3 => (
                        "set_param",
                        json!({"path": Self::chamber_path(), "param": "outer_delay", "value": 1}),
                        "invalid_params",
                    ),
                    4 => (
                        "get_state",
                        json!({"path": [{"place": "NoSuchPlace"}]}),
                        "unknown_net",
                    ),
                    5 => (
                        "get_state",
                        json!({"nested_id": "18446744073709551615"}),
                        "unknown_net",
                    ),
                    6 => (
                        "inject",
                        json!({"place": "Chamber", "port": "NoSuchPort", "token": 1}),
                        "unknown_place",
                    ),
                    _ => (
                        "inject",
                        json!({"place": "Chamber", "token": 1}),
                        "invalid_params",
                    ),
                };
                let resp = self.send(method, params)?;
                prop_assert_eq!(
                    resp["error"]["code"].as_str(),
                    Some(expected_code),
                    "{}: invalid nested request ({}) unexpected response: {:?}",
                    ctx,
                    method,
                    resp
                );
            }
        }

        self.check_all_states(&ctx)?;
        Ok(())
    }
}

// =============================================================================
// Property test entry points
// =============================================================================

proptest! {
    #![proptest_config(config(48))]

    /// Property A: randomized wire command sequences over a workbench net with
    /// timing, parameters, reservations, retries, place limits, and threaded
    /// functions agree with core `Net` truth after every command, obey
    /// still-clock wire laws, and never panic on malformed requests.
    #[test]
    fn runner_command_sequence_agrees_with_core(
        ops in proptest::collection::vec(arb_workbench_op(), 15..=40),
    ) {
        let mut h = WorkbenchHarness::new();
        let initial = h.state()?;
        assert_state_agrees_with_core(&initial, &h.shadow, Some(&h.status), "initial")?;

        for (idx, op) in ops.into_iter().enumerate() {
            h.execute(op, idx)?;
        }
    }

    /// Property B: randomized wire command sequences over a net with a subnet
    /// place (with port windows) and a carried-net token place agree with core
    /// `Net` truth across outer, subnet, and carried-net reads and mutations.
    #[test]
    fn runner_nested_subnet_wire_commands(
        ops in proptest::collection::vec(arb_nested_op(), 15..=35),
    ) {
        let mut h = NestedHarness::new();
        h.check_all_states("initial")?;

        for (idx, op) in ops.into_iter().enumerate() {
            h.execute(op, idx)?;
        }
    }
}
