//! A topology that is refused as it is read tells every fault it has at once
//! (`rules/nets-and-tokens.md` 2), place by place, transition by transition and
//! arc by arc, as a net that is built is refused.

use petritype_runner::protocol::{Place, Topology, Transition};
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
                "a `count`, which an arc that takes or reads declares as `list_of`"
            ),
            refused(
                "input arc \"x\"",
                "`cancels_reserved` and reads: only an arc that takes cancels what is reserved in \
                 the nets of the tokens it takes"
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

/// Every contradiction among the numbers of a quantitative place is told, and a
/// number of another JSON type hides none but those it would be judged in.
#[test]
fn every_contradiction_of_a_quantitative_place_is_told() {
    let of = |place: Value| {
        let mut topology = of_arcs(json!([]));
        let mut vat = json!({"name": "Vat", "quantity": "real", "absolute_tolerance": 0.0,
                             "relative_tolerance": 1e-9});
        let place = place.as_object().expect("an object").clone();
        vat.as_object_mut().expect("an object").extend(place);
        topology["places"][1] = vat;
        let prefix = "quantitative place \"Vat\" is one that no net has: ";
        let faults = told(topology).into_iter();
        faults
            .map(|fault| fault.strip_prefix(prefix).expect("of the vat").to_owned())
            .collect::<Vec<_>>()
    };
    let above = "the minimum 8.0 is above the capacity 5.0";
    let below = "the absolute tolerance is -1.0: it is 0 or more";
    let share = "the relative tolerance is 1.0: it is a share, less than 1";
    let no_capacity = "the capacity is a number, not \"five\"";
    let no_minimum = "the minimum is a number, not \"low\"";
    let too_large = "the absolute tolerance 4.0 and the relative tolerance 1e-09 allow";
    for (place, faults) in [
        (
            json!({"capacity": 5.0, "minimum": 8.0, "absolute_tolerance": -1.0}),
            vec![above, below],
        ),
        (
            json!({"capacity": 5.0, "minimum": 8.0, "absolute_tolerance": -1.0,
                   "relative_tolerance": 1.0}),
            vec![above, below, share],
        ),
        // The capacity is judged by nothing, and judges nothing.
        (
            json!({"capacity": "five", "minimum": 8.0, "absolute_tolerance": -1.0}),
            vec![no_capacity, below],
        ),
        (
            json!({"capacity": "five", "minimum": 8.0}),
            vec![no_capacity],
        ),
        // Nor is it by the 0 that a place has for its minimum where it says none.
        (
            json!({"capacity": -18.0, "minimum": "low"}),
            vec![no_minimum],
        ),
        (
            json!({"capacity": 5.0, "absolute_tolerance": 4.0}),
            vec![too_large],
        ),
        (
            json!({"capacity": 5.0, "minimum": "low", "absolute_tolerance": 4.0}),
            vec![no_minimum],
        ),
        (
            json!({"capacity": 5.0, "absolute_tolerance": 4.0, "relative_tolerance": "none"}),
            vec!["the relative_tolerance is a number, not \"none\""],
        ),
        (
            json!({"quantity": "whole", "capacity": "five", "absolute_tolerance": 1,
                   "relative_tolerance": 1}),
            vec![
                no_capacity,
                "an absolute tolerance is declared, and whole numbers are compared exactly",
                "a relative tolerance is declared, and whole numbers are compared exactly",
            ],
        ),
    ] {
        let told = of(place.clone());
        let each = told.iter().zip(&faults);
        assert!(
            told.len() == faults.len() && each.clone().all(|(told, begin)| told.starts_with(begin)),
            "{place}: {told:#?}"
        );
    }
}

/// A part that is not of its JSON shape tells each field of another JSON type, by
/// its name and the part's, after each it lacks, and what is wrong with its amount.
#[test]
fn every_field_of_another_json_type_is_told() {
    let mut topology = of_arcs(json!([
        {"name": "x", "place": 3, "transition": "Work", "direction": "in", "does": "take",
         "count": "x", "list_of": "x"},
        {"name": "water", "place": "Vat", "transition": "Work", "direction": "in",
         "does": "take", "amount": [], "chosen_by": 1},
        {"name": "back", "place": "Vat", "transition": "Work", "direction": "in",
         "does": 5, "amount": []},
        {"name": 1, "transition": 2, "place": "In", "direction": "out", "count": 1},
    ]));
    topology["places"] = json!([
        {"name": "In", "type_name": "int", "serializable": "yes", "group": 1, "capacity": "x",
         "minimum": "x"},
        {"name": "Vat", "quantity": "real", "port": "yes", "group": 1, "capacity": "x",
         "absolute_tolerance": -1.0, "relative_tolerance": 0.1},
        {"type_name": 1},
        "Out",
    ]);
    topology["transitions"] = json!([
        {"name": "Work", "runs": "sideways", "tries": "x", "auto_concurrency": -1, "per_thread": 1,
         "priority": 0, "switched_off_when_failed": false, "real_time_limit": 1.0},
    ]);
    topology["exposed"] = json!("yes");
    topology["groups"] = json!(3);
    let fields = topology.as_object_mut().expect("an object");
    fields.remove("tie_break");
    let faults = told(topology);
    let number = "invalid type: string \"x\", expected u32";
    let begins = [
        "missing field `tie_break`".to_owned(),
        "field `serializable` of place \"In\": invalid type: string \"yes\", expected a boolean"
            .into(),
        format!("field `capacity` of place \"In\": {number}"),
        format!("field `minimum` of place \"In\": {number}"),
        "field `group` of place \"In\": invalid type: integer `1`, expected a string".into(),
        "field `port` of quantitative place \"Vat\": invalid type: string \"yes\"".into(),
        "field `group` of quantitative place \"Vat\": invalid type: integer `1`".into(),
        "quantitative place \"Vat\" is one that no net has: the capacity is a number, not".into(),
        "quantitative place \"Vat\" is one that no net has: the absolute tolerance is -1.0".into(),
        "missing field `name`".into(),
        "field `type_name` of a place: invalid type: integer `1`, expected a string".into(),
        "invalid type: string \"Out\", expected a map".into(),
        "missing field `waits_for_launch`".into(),
        "field `auto_concurrency` of transition \"Work\": invalid value: integer `-1`".into(),
        "field `runs` of transition \"Work\": unknown variant `sideways`".into(),
        format!("field `tries` of transition \"Work\": {number}"),
        "field `place` of arc \"x\" of transition \"Work\": invalid type: integer `3`".into(),
        "field `list_of` of arc \"x\" of transition \"Work\": ".into(),
        "field `count` of arc \"x\" of transition \"Work\": ".into(),
        "input arc \"water\" of transition \"Work\" carries ".into(),
        "field `chosen_by` of arc \"water\" of transition \"Work\": invalid type".into(),
        "field `does` of arc \"back\" of transition \"Work\": data did not match".into(),
        "field `name` of an arc: invalid type: integer `1`, expected a string".into(),
        "field `transition` of an arc: invalid type: integer `2`, expected a string".into(),
        "field `groups` of the topology: invalid type: integer `3`, expected a sequence".into(),
        "field `exposed` of the topology: invalid type: string \"yes\"".into(),
    ];
    let each = faults.iter().zip(&begins);
    assert!(
        faults.len() == begins.len() && each.clone().all(|(told, begin)| told.starts_with(begin)),
        "{faults:#?}"
    );
}

/// A part read by itself, and not in a topology, tells the same.
#[test]
fn a_part_read_by_itself_tells_each_field_too() {
    let place = json!({"name": "In", "type_name": 1, "nested": "yes"});
    let refused = serde_json::from_value::<Place>(place).expect_err("two faults");
    assert_eq!(refused.to_string().split(ALSO).count(), 2, "{refused}");
    let work = json!({"name": "Work", "tries": "x", "per_thread": "x"});
    let refused = serde_json::from_value::<Transition>(work).expect_err("many faults");
    assert_eq!(refused.to_string().split(ALSO).count(), 7, "{refused}");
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
    let lacks = [
        "auto_concurrency",
        "per_thread",
        "priority",
        "runs",
        "waits_for_launch",
        "tries",
        "switched_off_when_failed",
    ];
    assert_eq!(
        faults,
        lacks.map(|field| format!("missing field `{field}`"))
    );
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

/// The faults of one arc come in the order an arc declares its parts
/// (`rules/nets-and-tokens.md` 2): its name, its place, whether it takes, reads
/// or inhibits there, how many, which ones, whether it cancels what is
/// reserved, what it reaches, and what a function gives it.
#[test]
fn the_faults_of_one_arc_come_in_the_order_declared() {
    let everything = json!({
        "transition": "Work", "list_of": "all", "count": 2, "at_most": 0,
        "recheck_limits_when_landing": true, "chosen_by": "binding_function",
        "reaches": [{"place": "Deck", "count": 0}], "cancels_reserved": true,
        "filter": {"function": "present", "key": "size"}, "passes_on": "y",
    });
    let arc = |more: Value| {
        let mut arc = everything.clone();
        let fields = arc.as_object_mut().expect("an object");
        fields.extend(more.as_object().expect("an object").clone());
        told(of_arcs(json!([arc])))
    };
    let in_order = |faults: Vec<String>, parts: &[&str]| {
        let each = faults.iter().zip(parts);
        assert!(
            faults.len() == parts.len() && each.clone().all(|(told, part)| told.contains(part)),
            "{parts:#?}\n{faults:#?}"
        );
    };
    let on =
        |place: &str, direction: &str| json!({"name": "x", "place": place, "direction": direction});
    // An arc of tokens that reads, and one that says nothing of what it does.
    let mut reads = on("In", "in");
    reads["does"] = json!("read");
    let limits = [
        "`count`",
        "`at_least`",
        "an `at_most` of 0",
        "`recheck_limits_when_landing`",
    ];
    let rest = ["`cancels_reserved`", "a reach entry", "`chosen_by`"];
    in_order(arc(reads), &[&limits[..], &rest].concat());
    in_order(
        arc(on("In", "in")),
        &[
            "`does`",
            "an `at_most` of 0",
            "`recheck_limits_when_landing`",
            "a reach entry",
        ],
    );
    let mut unsaid = on("In", "in");
    unsaid["count"] = json!({"as_many_as": "y"});
    unsaid["chosen_by"] = json!("a friend");
    in_order(
        arc(unsaid),
        &[
            "`does`",
            "a count of as many as",
            "an `at_most` of 0",
            "`recheck_limits_when_landing`",
            "a reach entry",
            "`chosen_by: \"a friend\"`",
        ],
    );
    // One that puts tokens.
    in_order(
        arc(on("In", "out")),
        &[
            "a `list_of`",
            "a most of 0",
            "both a count and a range",
            "`recheck_limits_when_landing`",
            "`cancels_reserved`",
            "`chosen_by`",
        ],
    );
    // One on a quantitative place.
    let mut takes = on("Vat", "in");
    takes["does"] = json!("take");
    takes["amount"] = json!([]);
    in_order(
        arc(takes),
        &[
            "a fixed `amount` and `at_most`",
            "`list_of`",
            "`count`",
            "`recheck_limits_when_landing`",
            "`passes_on`",
            "`filter`",
            "`cancels_reserved`",
            "`reaches`",
            "`chosen_by`",
        ],
    );
    // One whose fields are of another JSON type.
    in_order(
        arc(json!({
            "name": 1, "place": 1, "direction": "in", "does": "take", "list_of": [], "count": [],
            "amount": [], "passes_on": 1, "filter": 1, "cancels_reserved": 1, "reaches": 1,
            "chosen_by": 1, "recheck_limits_when_landing": 1,
        })),
        &[
            "field `name`",
            "field `place`",
            "field `list_of`",
            "field `count`",
            "a fixed `amount` and `at_most`",
            "field `recheck_limits_when_landing`",
            "field `passes_on`",
            "field `filter`",
            "field `cancels_reserved`",
            "field `reaches`",
            "field `chosen_by`",
        ],
    );
}
