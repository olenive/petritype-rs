//! A topology that is refused as it is read tells every fault it has at once
//! (`rules/nets-and-tokens.md` 2), place by place, transition by transition and
//! arc by arc, as a net that is built is refused.

use petritype_runner::protocol::Topology;
use serde_json::{Value, json};

const ALSO: &str = "; also, ";

fn told(topology: Value) -> Vec<String> {
    let refused = serde_json::from_value::<Topology>(topology).expect_err("it has faults");
    refused.to_string().split(ALSO).map(str::to_owned).collect()
}

/// `arcs` beside a place of tokens `In` and a quantitative one `Vat`.
fn of_arcs(arcs: Value) -> Value {
    json!({
        "places": [
            {"name": "In", "type_name": "int", "serializable": true},
            {"name": "Vat", "quantity": "whole"},
        ],
        "transitions": [], "tie_break": "first_declared", "arcs": arcs,
    })
}

#[test]
fn every_arc_a_reader_refuses_is_told() {
    let faults = told(of_arcs(json!([
        {"name": "x", "place": "In", "transition": "Work", "direction": "in", "does": "read",
         "count": 2, "cancels_reserved": true},
        {"name": "v", "place": "Vat", "transition": "Work", "direction": "in", "does": "take"},
        {"name": "y", "place": "In", "transition": "Work", "direction": "out", "count": 0,
         "list_of": 2},
        {"name": "w", "place": "Vat", "transition": "Work", "direction": "out"},
    ])));
    let refused = |arc: &str, why: &str| {
        format!("{arc} of transition \"Work\" carries {why}, which the protocol refuses there")
    };
    assert_eq!(
        faults,
        [
            refused(
                "input arc \"x\"",
                "`cancels_reserved` and reads: only an arc that takes cancels what is reserved in \
                 the nets of the tokens it takes"
            ),
            refused(
                "input arc \"x\"",
                "a `count`, which an arc that takes or reads declares as `list_of`"
            ),
            refused(
                "input arc \"v\"",
                "no `amount`, on quantitative place \"Vat\""
            ),
            refused("output arc \"y\"", "a `list_of`"),
            refused("output arc \"y\"", "a count of 0"),
            refused(
                "output arc \"w\"",
                "neither `amount` nor both `at_least` and `at_most`"
            ),
        ]
    );
}

#[test]
fn every_place_and_transition_a_reader_refuses_is_told_before_the_arcs() {
    let mut topology = of_arcs(json!([
        {"name": "y", "place": "In", "transition": "Work", "direction": "out", "count": 0},
    ]));
    topology["places"] = json!([
        {"name": "In", "type_name": "int", "capacity": 0},
        {"name": "Vat", "quantity": "real", "keys": [], "capacity": 1.0, "minimum": 2.0},
    ]);
    topology["transitions"] = json!([
        {"name": "Work", "runs": "thread", "tries": 1, "auto_concurrency": 1, "per_thread": 1, "waits_for_launch": false, "priority": 0, "switched_off_when_failed": false,
         "batch_at_least": 0, "batch_at_most": 0},
        {"name": "Rest", "runs": "thread", "tries": 1, "auto_concurrency": 1, "per_thread": 1, "waits_for_launch": false, "priority": 0, "switched_off_when_failed": false,
         "real_time_limit": 1.0,
         "batch_at_most": 2},
    ]);
    let faults = told(topology);
    let begin = |fault: &String| fault.split(' ').take(6).collect::<Vec<_>>().join(" ");
    assert_eq!(
        faults.iter().map(begin).collect::<Vec<_>>(),
        [
            "missing field `serializable` on place \"In\",",
            "place \"In\" carries a capacity of",
            "quantitative place \"Vat\" is one that",
            "quantitative place \"Vat\" is one that",
            "quantitative place \"Vat\" is one that",
            "missing field `real_time_limit` on transition \"Work\",",
            "transition \"Work\" carries a `batch_at_least` of",
            "transition \"Work\" carries a `batch_at_most` of",
            "missing field `batch_at_least` on transition \"Rest\",",
            "output arc \"y\" of transition \"Work\"",
        ],
        "{faults:#?}"
    );
}

#[test]
fn a_topology_that_lacks_a_field_says_that_first() {
    let mut topology = of_arcs(json!([
        {"name": "y", "place": "In", "transition": "Work", "direction": "out", "count": 0},
    ]));
    let fields = topology.as_object_mut().expect("an object");
    fields.remove("tie_break");
    let faults = told(topology);
    assert_eq!(faults.len(), 2, "{faults:?}");
    assert_eq!(faults[0], "missing field `tie_break`");
}

/// Two parts refused in the same words are told once.
#[test]
fn a_fault_in_the_same_words_is_told_once() {
    let mut topology = of_arcs(json!([]));
    topology["transitions"] = json!([{"name": "One"}, {"name": "Two"}]);
    let faults = told(topology);
    assert_eq!(faults.len(), 1, "{faults:?}");
}

/// What follows from a fault told is left out: the amount of an arc that has one
/// of no kind, and that an output arc carries no number where it carries what
/// goes elsewhere.
#[test]
fn what_follows_from_a_fault_told_is_left_out() {
    let arc = |more: Value| {
        let mut arc = json!({"name": "a", "place": "Vat", "transition": "Work", "direction": "in",
                             "does": "take"});
        let more = more.as_object().expect("an object").clone();
        arc.as_object_mut().expect("an object").extend(more);
        told(of_arcs(json!([arc])))
    };
    let faults = arc(json!({"amount": "all"}));
    assert_eq!(faults.len(), 1, "{faults:?}");
    let faults = arc(json!({"direction": "out", "count": 2}));
    assert_eq!(faults.len(), 1, "{faults:?}");
    let faults = arc(json!({"place": "In", "direction": "out", "list_of": 2}));
    assert_eq!(faults.len(), 1, "{faults:?}");
    // A least is not judged by a most of 0, of what an entry puts and of what it takes.
    for entry in [
        json!({"place": "Door", "at_least": 3, "at_most": 0}),
        json!({"place": "Door", "removes_at_least": 3, "removes_at_most": 0}),
    ] {
        let faults = arc(json!({"place": "In", "reaches": [entry]}));
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert!(faults[0].contains("most of 0"), "{faults:?}");
    }
    let mut topology = of_arcs(json!([]));
    topology["transitions"] = json!([
        {"name": "Work", "runs": "thread", "tries": 1, "auto_concurrency": 1, "per_thread": 1,
         "waits_for_launch": false, "priority": 0, "switched_off_when_failed": false,
         "real_time_limit": 1.0, "batch_at_least": 1_u64 << 63, "batch_at_most": 3},
    ]);
    let faults = told(topology);
    assert_eq!(faults.len(), 1, "{faults:?}");
}
