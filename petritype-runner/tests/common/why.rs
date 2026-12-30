//! What an `execution_stopped` says of why the run ended (PROTOCOL.md §6.3),
//! for the tests that compare the rest of the line.

use petritype_runner::protocol::WaitedFor;
use serde_json::{Value, json};

/// `params`, those of an `execution_stopped`, without `ended_because`,
/// `reasons` and `waits_for`, once these agree with each other and with its
/// `reason`: a run that failed has none of them.
#[track_caller]
pub fn without_why(params: &Value) -> Value {
    let mut rest = params.clone();
    let fields = rest.as_object_mut().expect("params");
    if fields.contains_key("error_type") {
        let why = ["ended_because", "reasons", "waits_for"];
        assert!(
            !why.iter().any(|field| fields.contains_key(*field)),
            "{params}"
        );
        return rest;
    }
    let ended_because = fields.remove("ended_because").expect("a primary reason");
    let reasons = fields.remove("reasons").expect("every reason");
    let reasons = reasons.as_array().expect("a list");
    assert_eq!(reasons[0], ended_because, "{params}");
    let waits_for = fields.remove("waits_for");
    let waits = reasons.contains(&json!("waiting"));
    assert_eq!(waits_for.is_some(), waits, "{params}");
    let named: Vec<WaitedFor> = waits_for
        .map(|named| serde_json::from_value(named).expect("the wire's own type reads it"))
        .unwrap_or_default();
    assert_eq!(!named.is_empty(), waits, "{params}");
    let reason = match ended_because.as_str() {
        Some("instant_reached") => "until_reached",
        Some("waiting") => "waiting",
        Some("at_rest") => "no_enabled_transitions",
        other => panic!("{other:?}: {params}"),
    };
    assert_eq!(params["reason"], reason, "{params}");
    // What the net waits for as one answer is among the names.
    let waiting = &params["waiting"];
    if let Some(transition) = waiting["transition"].as_str() {
        let is_it = |each: &WaitedFor| each.transition.as_deref() == Some(transition);
        let named = named.iter().any(is_it);
        assert!(named || params["reason"] == "until_reached", "{params}");
    }
    rest
}
