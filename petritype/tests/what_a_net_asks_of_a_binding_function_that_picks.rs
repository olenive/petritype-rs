//! What a net asks of a binding function that picks the tokens of an arc
//! of a number, recorded call by call, as
//! `what_a_net_asks_of_its_binding_function.rs` records one that decides an
//! arc of all: worked example 2 of the rules
//! (`support/picking_calls.rs`).
//!
//! The engine picks `small`; `heaviest_two` answers p2 and p4, 18 kg;
//! `fits` refuses; the search goes back to `large`, where `heaviest_two` is
//! handed the same and its kept answer serves; `fits` passes. `Weigh`,
//! reserved before the act, reads one parcel, which is then no candidate;
//! where that leaves fewer parcels than two, `heaviest_two` is not asked
//! and `Load` waits for a free parcel with the oldest two, which `fits` is
//! asked of, as of any binding a transition waits with. `|` marks where a
//! program's next call begins. Nothing waits: every transition function is
//! inline, and nothing reads a clock.

use std::panic::{AssertUnwindSafe, catch_unwind};

use petritype::drivers::{self, Limits, Mode};
#[path = "support/picking_calls.rs"]
mod picking_calls;

use picking_calls::{Asked, FAILS, GOES_BACK, READ, SHORT, WAITING, net_of};

/// The words a panic of `call` carried, or `None` where it did not panic.
fn panicked<R>(call: impl FnOnce() -> R) -> Option<String> {
    catch_unwind(AssertUnwindSafe(call)).err().map(|payload| {
        payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| {
                payload
                    .downcast_ref::<&str>()
                    .map(|words| (*words).to_owned())
            })
            .unwrap_or_default()
    })
}

const LISTING: &str = "listing";
const FIRE: &str = "fire";
const STEP: &str = "step";
const RUN: &str = "run";

/// What `act` asks in `situation`, on a net of its own, after `Weigh` is
/// reserved where it reads: the listing a program reads, then the status of
/// `Load` alone and what the net waits for; a fire of `Load`; a step; a
/// sequential run to rest. A panic the act meets is the binding
/// function's, in the failing situation alone.
fn asked_by(act: &str, situation: &'static str) -> Vec<String> {
    let asked = Asked::default();
    let (mut net, load, weigh) = net_of(situation, &asked);
    if situation == READ || situation == WAITING {
        net.fire(weigh).expect("Weigh is reserved").expect("named");
        asked.clear();
    }
    let failed = match act {
        LISTING => panicked(|| {
            let _ = net.transition_statuses();
            asked.record("|".to_owned());
            let _ = net.transition_status(load);
            asked.record("|".to_owned());
            let _ = net.waiting();
        }),
        FIRE => panicked(|| net.fire(load)),
        STEP => panicked(|| net.step()),
        RUN => panicked(|| drivers::run(&mut net, Mode::Sequential, Limits::default())),
        other => panic!("no act is named {other:?}"),
    };
    if let Some(words) = failed {
        assert!(
            situation == FAILS
                && words.contains("answered 3 tokens for input arc \"parcels\", which takes 2"),
            "{situation}, {act}: {words}"
        );
    }
    asked.calls()
}

const ALL: &str = "[p1, p2, p3, p4, p5, p6, p7, p8, p9, p10]";

/// What each act asks in each situation, as the Python library's twin
/// records it.
fn expected() -> Vec<(&'static str, &'static str, String)> {
    let back = format!("heaviest_two({ALL}) fits([p2, p4], small) fits([p2, p4], large)");
    let read = "heaviest_two([p1, p2, p3, p5, p6, p7, p8, p9, p10]) fits([p2, p8], small) \
                fits([p2, p8], large)";
    let left = "[p1, p3, p5, p6, p7, p8, p9, p10]";
    vec![
        (GOES_BACK, LISTING, format!("{back} | |")),
        (GOES_BACK, FIRE, format!("{back} load([p2, p4], large)")),
        (GOES_BACK, STEP, format!("{back} load([p2, p4], large)")),
        (
            GOES_BACK,
            RUN,
            format!(
                "{back} load([p2, p4], large) heaviest_two({left}) fits([p6, p8], small) \
                 load([p6, p8], small)"
            ),
        ),
        (READ, LISTING, format!("{read} | |")),
        (READ, FIRE, format!("{read} load([p2, p8], large)")),
        (
            FAILS,
            LISTING,
            format!("heaviest_two({ALL}) | heaviest_two({ALL}) | heaviest_two({ALL})"),
        ),
        (FAILS, FIRE, format!("heaviest_two({ALL})")),
        (SHORT, LISTING, "| |".to_owned()),
        (WAITING, LISTING, "fits([p1, p2], small) | |".to_owned()),
    ]
}

#[test]
fn an_act_asks_what_is_recorded() {
    for (situation, act, expected) in expected() {
        assert_eq!(
            asked_by(act, situation).join(" "),
            expected,
            "{situation}, {act}"
        );
    }
}

/// No act asks a function twice with the same inputs in one piece of work:
/// a firing's transition function ends one, as does the program's next
/// call where a failure asks afresh.
#[test]
fn no_act_asks_a_function_twice_with_the_same_inputs_in_one_piece_of_work() {
    for (situation, act, _) in expected() {
        let calls = asked_by(act, situation);
        let mut seen: Vec<&String> = Vec::new();
        for call in &calls {
            if call.starts_with("load(") || (call == "|" && situation == FAILS) {
                seen.clear();
                continue;
            }
            if call == "|" {
                continue;
            }
            assert!(
                !seen.contains(&call),
                "{situation}, {act}: {call} in {calls:?}"
            );
            seen.push(call);
        }
    }
}

#[test]
fn where_a_token_in_use_would_make_up_its_number_the_status_says_it_waits() {
    let (mut net, load, weigh) = net_of(WAITING, &Asked::default());
    assert!(net.transition_status(load).expect("Load").enabled);
    net.fire(weigh).expect("Weigh is reserved").expect("named");
    let told = net.transition_status(load).expect("Load");
    assert_eq!(
        (told.enabled, told.waiting_for_free_token, told.firable),
        (true, true, true),
        "firable, it cannot launch until p2 is free"
    );
}

#[test]
fn with_one_parcel_on_the_shelf_it_is_not_enabled_and_does_not_wait() {
    let (net, load, _) = net_of(SHORT, &Asked::default());
    let told = net.transition_status(load).expect("Load");
    assert_eq!((told.enabled, told.waiting_for_free_token), (false, false));
}
